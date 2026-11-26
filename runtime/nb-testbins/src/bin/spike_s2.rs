//! Spike S2: seccomp SECCOMP_RET_TRAP + SIGSYS handler inside the app sandbox.
//! Measures trap cost, checks the instruction-pointer allow range, inheritance,
//! and which privileged syscalls the platform's own filter kills.

#[cfg(not(target_os = "android"))]
fn main() {}

#[cfg(target_os = "android")]
fn main() {
    android::main()
}

#[cfg(target_os = "android")]
mod android {
    use nb_testbins::{check, describe, fact, finish};
    use std::time::Instant;

    const FAKE_PPID: i64 = 123_456;
    const SECCOMP_RET_TRAP: u32 = 0x0003_0000;
    const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;

    #[cfg(target_arch = "aarch64")]
    const MY_AUDIT_ARCH: u32 = 0xC000_00B7;
    #[cfg(target_arch = "arm")]
    const MY_AUDIT_ARCH: u32 = 0x4000_0028;

    const fn stmt(code: u16, k: u32) -> libc::sock_filter {
        libc::sock_filter {
            code,
            jt: 0,
            jf: 0,
            k,
        }
    }
    const fn jump(code: u16, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
        libc::sock_filter { code, jt, jf, k }
    }
    const LD_ABS: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
    const JEQ: u16 = 0x15;
    const JGE: u16 = 0x35;
    const RET: u16 = 0x06;

    /// Trap `nr` unless the instruction pointer is inside [lo, hi).
    fn filter(nr: u32, lo: u64, hi: u64) -> Vec<libc::sock_filter> {
        assert_eq!(
            lo >> 32,
            (hi - 1) >> 32,
            "range must not cross a 4 GiB boundary"
        );
        vec![
            stmt(LD_ABS, 4),                    // arch
            jump(JEQ, MY_AUDIT_ARCH, 0, 8),     // other arch -> allow
            stmt(LD_ABS, 0),                    // nr
            jump(JEQ, nr, 0, 6),                // other syscall -> allow
            stmt(LD_ABS, 12),                   // ip high word
            jump(JEQ, (lo >> 32) as u32, 0, 5), // -> trap
            stmt(LD_ABS, 8),                    // ip low word
            jump(JGE, lo as u32, 0, 3),         // below range -> trap
            jump(JGE, hi as u32, 2, 0),         // above range -> trap
            stmt(RET, SECCOMP_RET_ALLOW),
            stmt(RET, SECCOMP_RET_ALLOW),
            stmt(RET, SECCOMP_RET_TRAP),
        ]
    }

    extern "C" fn on_sigsys(_sig: i32, _info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
        // SAFETY: the kernel passes a valid ucontext for an SA_SIGINFO handler.
        unsafe {
            let uc = ctx as *mut libc::ucontext_t;
            #[cfg(target_arch = "aarch64")]
            {
                (*uc).uc_mcontext.regs[0] = FAKE_PPID as u64;
            }
            #[cfg(target_arch = "arm")]
            {
                (*uc).uc_mcontext.arm_r0 = FAKE_PPID as _;
            }
        }
    }

    fn seccomp_status() -> String {
        std::fs::read_to_string("/proc/self/status")
            .unwrap_or_default()
            .lines()
            .filter(|l| l.starts_with("Seccomp") || l.starts_with("NoNewPrivs"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn bench(label: &str, f: impl Fn() -> i64) -> f64 {
        const N: u32 = 200_000;
        let t = Instant::now();
        let mut acc = 0i64;
        for _ in 0..N {
            acc = acc.wrapping_add(f());
        }
        let ns = t.elapsed().as_nanos() as f64 / N as f64;
        std::hint::black_box(acc);
        fact(label, &format!("{ns:.0} ns/call"));
        ns
    }

    /// Runs a syscall with harmless bogus arguments in a child and reports
    /// whether it returned an error or the process was killed.
    fn probe(name: &str, nr: libc::c_long, args: [usize; 3]) {
        // SAFETY: fork/waitpid; the child issues one syscall and exits.
        let r = unsafe {
            let pid = libc::fork();
            if pid == 0 {
                let r = libc::syscall(nr, args[0], args[1], args[2]);
                libc::_exit(if r < 0 { *libc::__errno() & 0xff } else { 0 });
            }
            let mut st = 0;
            libc::waitpid(pid, &mut st, 0);
            if libc::WIFSIGNALED(st) {
                format!("KILLED signal {}", libc::WTERMSIG(st))
            } else {
                match libc::WEXITSTATUS(st) {
                    0 => "returned success".to_string(),
                    e => format!("errno {e} ({})", std::io::Error::from_raw_os_error(e)),
                }
            }
        };
        fact(&format!("probe_{name}"), &r);
    }

    pub fn main() {
        fact("arch", std::env::consts::ARCH);
        fact("status_before", &seccomp_status());

        // Which syscalls does the platform filter already kill or refuse?
        let bad = usize::MAX; // invalid pointer / fd
        probe("mount", libc::SYS_mount, [bad, bad, bad]);
        probe("umount2", libc::SYS_umount2, [bad, 0, 0]);
        probe("chroot", libc::SYS_chroot, [bad, 0, 0]);
        probe("pivot_root", libc::SYS_pivot_root, [bad, bad, 0]);
        probe(
            "unshare_newns",
            libc::SYS_unshare,
            [libc::CLONE_NEWNS as usize, 0, 0],
        );
        probe(
            "unshare_newuser",
            libc::SYS_unshare,
            [libc::CLONE_NEWUSER as usize, 0, 0],
        );
        probe("setns", libc::SYS_setns, [bad, 0, 0]);
        probe("setuid_0", libc::SYS_setuid, [0, 0, 0]);
        probe("setgid_0", libc::SYS_setgid, [0, 0, 0]);
        probe("setgroups", libc::SYS_setgroups, [0, 0, 0]);
        probe("sethostname", libc::SYS_sethostname, [bad, 1, 0]);
        probe("swapon", libc::SYS_swapon, [bad, 0, 0]);
        probe("init_module", libc::SYS_init_module, [bad, 0, bad]);
        probe(
            "mknodat_chr",
            libc::SYS_mknodat,
            [bad, bad, libc::S_IFCHR as usize],
        );
        probe("ptrace_traceme", libc::SYS_ptrace, [0, 0, 0]);
        probe(
            "memfd_create",
            libc::SYS_memfd_create,
            [c"x".as_ptr() as usize, 0, 0],
        );
        probe("userfaultfd", libc::SYS_userfaultfd, [0, 0, 0]);
        probe("bpf", libc::SYS_bpf, [0, bad, 0]);
        probe("perf_event_open", libc::SYS_perf_event_open, [bad, 0, 0]);
        probe(
            "setpriority_neg",
            libc::SYS_setpriority,
            [0, 0, (-10i64) as usize],
        );
        probe("capset", libc::SYS_capset, [bad, bad, 0]);
        probe("acct", libc::SYS_acct, [bad, 0, 0]);
        probe("settimeofday", libc::SYS_settimeofday, [bad, 0, 0]);
        probe("syslog", libc::SYS_syslog, [3, bad, 0]);

        // Baseline cost before our filter exists.
        // SAFETY: getppid has no preconditions.
        let direct = bench("getppid_direct", || unsafe { libc::getppid() as i64 });

        // Calls made through libc's generic syscall() are allowed by IP range;
        // calls through getppid() are trapped.
        let lo = libc::syscall as *const () as usize as u64 & !1; // clear the Thumb bit
        let prog_vec = filter(libc::SYS_getppid as u32, lo, lo + 96);
        let prog = libc::sock_fprog {
            len: prog_vec.len() as u16,
            filter: prog_vec.as_ptr() as *mut _,
        };

        // SAFETY: valid sigaction and filter program; both outlive the calls.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_sigsys as *const () as usize;
            sa.sa_flags = libc::SA_SIGINFO | libc::SA_NODEFER;
            fact(
                "sigaction_sigsys",
                &describe(libc::sigaction(libc::SIGSYS, &sa, std::ptr::null_mut()) as i64),
            );
            fact(
                "prctl_no_new_privs",
                &describe(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) as i64),
            );
            let r = libc::prctl(
                libc::PR_SET_SECCOMP,
                2, /* SECCOMP_MODE_FILTER */
                &prog as *const _,
            );
            fact("prctl_set_seccomp_filter", &describe(r as i64));
            check(r == 0, "second seccomp filter can be installed");
        }
        fact("status_after", &seccomp_status());

        // SAFETY: getppid / syscall(getppid) have no preconditions.
        unsafe {
            check(
                libc::getppid() as i64 == FAKE_PPID,
                "trapped call returns the handler's value",
            );
            check(
                libc::syscall(libc::SYS_getppid) as i64 != FAKE_PPID,
                "call from the allowed IP range is not trapped",
            );
        }
        // SAFETY: as above.
        let trapped = bench("getppid_trapped", || unsafe { libc::getppid() as i64 });
        // SAFETY: as above.
        bench("getppid_allowed_by_ip_range", || unsafe {
            libc::syscall(libc::SYS_getppid) as i64
        });
        fact("trap_overhead", &format!("{:.0} ns", trapped - direct));

        // The platform's own filter answers setuid with SECCOMP_RET_TRAP. With a
        // SIGSYS handler installed, that trap should reach our handler instead
        // of killing the process, so the shim can emulate such calls.
        // SAFETY: setuid(0) either fails or is intercepted; it cannot succeed.
        let r = unsafe { libc::syscall(libc::SYS_setuid, 0) } as i64;
        let how = if r == FAKE_PPID {
            "handled by our SIGSYS handler".to_string()
        } else {
            describe(r)
        };
        fact("platform_trapped_setuid_with_handler", &how);

        // Inheritance: thread and fork.
        // SAFETY: getppid has no preconditions.
        let t = std::thread::spawn(|| unsafe { libc::getppid() as i64 })
            .join()
            .unwrap();
        check(t == FAKE_PPID, "filter and handler apply to new threads");
        // SAFETY: fork/waitpid; child only calls getppid and _exit.
        unsafe {
            let pid = libc::fork();
            if pid == 0 {
                libc::_exit(if libc::getppid() as i64 == FAKE_PPID {
                    0
                } else {
                    1
                });
            }
            let mut st = 0;
            libc::waitpid(pid, &mut st, 0);
            check(
                libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0,
                "filter and handler survive fork",
            );
        }

        // A blocked SIGSYS must not hide the trap: the kernel forces delivery
        // (and kills the process if the handler cannot run).
        // SAFETY: fork/waitpid; child blocks SIGSYS then issues the trapped call.
        unsafe {
            let pid = libc::fork();
            if pid == 0 {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigfillset(&mut set);
                libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
                libc::_exit(if libc::getppid() as i64 == FAKE_PPID {
                    0
                } else {
                    1
                });
            }
            let mut st = 0;
            libc::waitpid(pid, &mut st, 0);
            let r = if libc::WIFSIGNALED(st) {
                format!("KILLED signal {}", libc::WTERMSIG(st))
            } else {
                format!("exit {}", libc::WEXITSTATUS(st))
            };
            fact("trap_while_sigsys_blocked", &r);
        }

        finish()
    }
}
