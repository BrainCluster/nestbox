//! One CPU for a uniprocessor ROM (the `uniprocessor` profile, card E4).
//!
//! Google's Android 4.4 images are built for a single-CPU emulator: their
//! atomics and locks have no memory barriers, so two cores running the
//! guest at once corrupt its heaps. Pinning the first process once is not
//! enough, for two reasons seen on the F3 (kernel 4.19):
//!
//! - The kernel resets a task's affinity to its cpuset whenever it moves
//!   the task off a CPU it may no longer use: when the cpuset changes, and
//!   when Qualcomm's `core_ctl` parks ("isolates") an idle big core. Parked
//!   cores also refuse new pins (`EINVAL`).
//! - Which cores get parked changes all the time; only the slowest cluster
//!   is never parked (its `core_ctl` is off).
//!
//! So the guest runs on a CPU of the slowest cluster, one that is also in
//! the phone's `background` cpuset where it can tell (so that it stays when
//! the app goes to the background), and a keeper thread pins every guest
//! thread to it again within milliseconds of a reset.

/// The CPUs of a cpuset list such as `0-2,4-7`.
pub fn parse_list(s: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for part in s.trim().split(',').filter(|p| !p.is_empty()) {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
            out.extend(a..=b);
        }
    }
    out
}

/// The CPU for the guest among `allowed`: one of the lowest capacity, in
/// `background` if any of those is, the highest-numbered (CPU 0 takes most
/// interrupts).
pub fn choose(
    allowed: &[usize],
    capacity: impl Fn(usize) -> u32,
    background: &[usize],
) -> Option<usize> {
    let low = allowed.iter().map(|&c| capacity(c)).min()?;
    let slow: Vec<usize> = allowed
        .iter()
        .copied()
        .filter(|&c| capacity(c) == low)
        .collect();
    slow.iter()
        .copied()
        .filter(|c| background.contains(c))
        .max()
        .or_else(|| slow.iter().copied().max())
}

#[cfg(target_os = "android")]
pub use os::*;

#[cfg(target_os = "android")]
mod os {
    use std::collections::HashSet;
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// How often the first process's affinity is looked at.
    const CHECK: Duration = Duration::from_millis(10);
    /// How often every guest thread is looked at anyway (new processes
    /// forked from one not pinned again yet, a task moved on its own).
    const SWEEP: Duration = Duration::from_millis(200);

    // CPU_SETSIZE is not a usize on every target.
    #[allow(clippy::unnecessary_cast)]
    fn cpus_of(tid: i32) -> Option<Vec<usize>> {
        // SAFETY: cpu_set_t is plain data; valid pointer and size.
        unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            if libc::sched_getaffinity(tid, size_of::<libc::cpu_set_t>(), &mut set) != 0 {
                return None;
            }
            Some(
                (0..libc::CPU_SETSIZE as usize)
                    .filter(|&c| libc::CPU_ISSET(c, &set))
                    .collect(),
            )
        }
    }

    fn set_cpu(tid: i32, cpu: usize) -> bool {
        // SAFETY: plain data; cpu is below CPU_SETSIZE; valid pointer and size.
        unsafe {
            let mut one: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_SET(cpu, &mut one);
            libc::sched_setaffinity(tid, size_of::<libc::cpu_set_t>(), &one) == 0
        }
    }

    fn capacity(cpu: usize) -> u32 {
        std::fs::read_to_string(format!("/sys/devices/system/cpu/cpu{cpu}/cpu_capacity"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    fn pick_from(allowed: &[usize]) -> Option<usize> {
        let background = std::fs::read_to_string("/dev/cpuset/background/cpus")
            .map(|s| super::parse_list(&s))
            .unwrap_or_default();
        super::choose(allowed, capacity, &background)
    }

    /// The CPU the guest is to run on, among those this process may use.
    pub fn pick() -> Option<usize> {
        pick_from(&cpus_of(0)?)
    }

    /// The CPU a running guest is on (its first process, `init`), for a
    /// command that joins it (`nb-run run`): it must be on the same one
    /// from its first instruction, the keeper is not fast enough for a
    /// process that starts binder threads at once (`pm`).
    pub fn guest_cpu(init: i32) -> Option<usize> {
        match cpus_of(init).as_deref() {
            Some(&[c]) => Some(c),
            _ => pick(),
        }
    }

    /// Pins the calling process (before it execs the guest's first program).
    pub fn pin_self(cpu: usize) -> bool {
        set_cpu(0, cpu)
    }

    /// Starts the keeper thread for the guest whose first process is
    /// `first` and whose processes have the container root `root`. It ends
    /// when `first` is gone.
    pub fn keep(first: i32, root: PathBuf, cpu: usize) {
        let spawned = std::thread::Builder::new()
            .name("nb-cpupin".into())
            .spawn(move || Keeper::new(first, root, cpu).run());
        if let Err(e) = spawned {
            eprintln!("nb-run: cannot start the CPU keeper: {e}");
        }
    }

    struct Keeper {
        first: i32,
        root: PathBuf,
        cpu: usize,
        /// Processes known to be the guest's or another container's (by
        /// pid, pruned by each sweep's listing of /proc).
        guest: HashSet<i32>,
        other: HashSet<i32>,
        resets: u32,
        moves: u32,
    }

    impl Keeper {
        fn new(first: i32, root: PathBuf, cpu: usize) -> Keeper {
            Keeper {
                first,
                root,
                cpu,
                guest: HashSet::new(),
                other: HashSet::new(),
                resets: 0,
                moves: 0,
            }
        }

        fn run(mut self) {
            let mut last_sweep = Instant::now() - SWEEP;
            loop {
                let Some(m) = cpus_of(self.first) else {
                    return;
                };
                // (Empty once, right after the fork, on the phone.)
                let reset = !m.is_empty() && m != [self.cpu];
                if reset {
                    self.resets += 1;
                    if self.resets <= 5 {
                        eprintln!(
                            "nb-run: the guest's CPUs were reset to {m:?}; pinning it to one again"
                        );
                    }
                }
                if reset || last_sweep.elapsed() >= SWEEP {
                    self.sweep(true);
                    last_sweep = Instant::now();
                }
                std::thread::sleep(CHECK);
            }
        }

        /// Pins every thread of every guest process that is not on `cpu`.
        fn sweep(&mut self, again: bool) {
            let Ok(dir) = std::fs::read_dir("/proc") else {
                return;
            };
            let me = std::process::id() as i32;
            let mut seen = HashSet::new();
            let mut moved = false;
            for e in dir.flatten() {
                let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else {
                    continue;
                };
                if pid == me {
                    continue;
                }
                seen.insert(pid);
                if self.other.contains(&pid) {
                    continue;
                }
                if !self.guest.contains(&pid) {
                    // A process without a state area may still be starting:
                    // it is looked at again next time.
                    match crate::broker::guest_root_of(pid) {
                        Some(r) if r == self.root.as_os_str().as_bytes() => {
                            self.guest.insert(pid);
                        }
                        Some(_) => {
                            self.other.insert(pid);
                            continue;
                        }
                        None => continue,
                    }
                }
                let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
                    continue;
                };
                for t in tasks.flatten() {
                    let Some(tid) = t.file_name().to_str().and_then(|s| s.parse::<i32>().ok())
                    else {
                        continue;
                    };
                    let Some(m) = cpus_of(tid) else {
                        continue;
                    };
                    if m == [self.cpu] || set_cpu(tid, self.cpu) {
                        continue;
                    }
                    // The CPU is not one this task may use (another cpuset,
                    // or parked): move the whole guest to one it may.
                    if let Some(c) = pick_from(&m).filter(|&c| c != self.cpu) {
                        if self.moves < 5 {
                            eprintln!(
                                "nb-run: thread {tid} cannot use CPU {}; the guest moves to CPU {c}",
                                self.cpu
                            );
                        }
                        self.moves += 1;
                        self.cpu = c;
                        moved = true;
                    }
                }
            }
            self.guest.retain(|p| seen.contains(p));
            self.other.retain(|p| seen.contains(p));
            if moved && again {
                self.sweep(false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists() {
        assert_eq!(parse_list("0-2,4-7\n"), [0, 1, 2, 4, 5, 6, 7]);
        assert_eq!(parse_list("3"), [3]);
        assert_eq!(parse_list(""), [] as [usize; 0]);
    }

    #[test]
    fn choice() {
        // The F3: four little cores (313), three gold (777), one prime;
        // background has 0-2.
        let cap = |c: usize| match c {
            0..=3 => 313,
            4..=6 => 777,
            _ => 1024,
        };
        let all: Vec<usize> = (0..8).collect();
        assert_eq!(choose(&all, cap, &[0, 1, 2]), Some(2));
        // Without a readable background cpuset: the highest little core.
        assert_eq!(choose(&all, cap, &[]), Some(3));
        // Allowed only big cores: the slowest of those.
        assert_eq!(choose(&[5, 6, 7], cap, &[0, 1, 2]), Some(6));
        assert_eq!(choose(&[], cap, &[]), None);
    }
}
