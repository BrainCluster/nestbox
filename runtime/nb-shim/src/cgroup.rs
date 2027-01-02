//! Process groups of Android's libprocessgroup, and whom a guest may signal
//! (syscalls.md section 21).
//!
//! Android puts each service and app in a cgroup of its own,
//! `<root>/uid_<uid>/pid_<pid>`, and kills what its `cgroup.procs` lists.
//! An app cannot mount cgroups: here they are ordinary folders. The list is
//! made when it is read, from the processes that are alive, and a folder
//! without processes can be removed.
//!
//! A process belongs to group P if it wrote itself there or descends from
//! one that did (`ProcState::cgroup`, kept across fork and exec), or if its
//! job-control process group is P (services, which init puts there).

use crate::net::peer_read;
use crate::sys;
use crate::sys::*;
use core::mem::offset_of;
use nb_abi::errno::*;
use nb_abi::{ProcState, ShortPath, nr};

const PROCS: &[u8] = b"/cgroup.procs";
const EVENTS: &[u8] = b"/cgroup.events";

fn number(b: &[u8]) -> Option<i32> {
    if b.is_empty() || b.len() > 9 || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(b.iter().fold(0, |n, c| n * 10 + (c - b'0') as i32))
}

/// The pid of a group's folder, `.../uid_<uid>/pid_<pid>`.
fn group_dir(guest: &[u8]) -> Option<i32> {
    let (rest, last) = split(guest)?;
    let pid = number(last.strip_prefix(b"pid_")?)?;
    let (_, uid) = split(rest)?;
    number(uid.strip_prefix(b"uid_")?)?;
    Some(pid)
}

fn split(p: &[u8]) -> Option<(&[u8], &[u8])> {
    let slash = p.iter().rposition(|&b| b == b'/')?;
    Some((&p[..slash], &p[slash + 1..]))
}

/// The pid of the group whose `cgroup.procs` this is.
pub fn list_of(guest: &[u8]) -> Option<i32> {
    group_dir(guest.strip_suffix(PROCS)?)
}

/// The group whose `cgroup.events` this is, and the length of its folder's
/// name.
pub fn events_of(guest: &[u8]) -> Option<(i32, usize)> {
    Some((group_dir(guest.strip_suffix(EVENTS)?)?, EVENTS.len()))
}

/// The guest opened its group's list for writing. Zygote's child does so
/// for itself; init does for a service, which its process group finds.
pub fn joined(group: i32) {
    // SAFETY: no preconditions; a field of our own state.
    unsafe {
        if sys!(nr::GETPID) == group as isize {
            (*st_mut()).cgroup = group;
        }
    }
}

/// `/proc/<pid>/<leaf>`, NUL-terminated.
fn proc_path(pid: i32, leaf: &[u8]) -> [u8; 40] {
    let mut d = [0u8; 20];
    let digits = fmt_dec(pid.max(0) as u64, &mut d);
    let mut out = [0u8; 40];
    let mut n = 0;
    for part in [b"/proc/" as &[u8], digits, leaf] {
        out[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    out
}

/// The process is of this container (and not a zombie).
fn is_guest(pid: i32) -> bool {
    peer_read::<ShortPath>(pid, offset_of!(ProcState, root))
        .is_some_and(|r| r.as_bytes() == st().root.as_bytes())
}

fn is_member(pid: i32, group: i32) -> bool {
    // SAFETY: no pointers.
    let job = unsafe { sys!(nr::GETPGID, pid) } == group as isize;
    let own = peer_read::<i32>(pid, offset_of!(ProcState, cgroup));
    match own {
        // A process that is in another group stays there: apps share the
        // zygote's process group.
        Some(0) => job && is_guest(pid),
        Some(g) => g == group && is_guest(pid),
        None => false,
    }
}

/// Calls `f` with every process that may be a guest's.
fn each_process(mut f: impl FnMut(i32) -> bool) {
    let mut buf = [0u64; 256];
    let bytes = core::mem::size_of_val(&buf);
    // SAFETY: valid path and buffer; the kernel fills whole records.
    unsafe {
        let dir = sys!(
            nr::OPENAT,
            AT_FDCWD,
            c"/proc".as_ptr(),
            O_RDONLY | O_DIRECTORY | O_CLOEXEC
        );
        if is_err(dir) {
            return;
        }
        'all: loop {
            let n = sys!(nr::GETDENTS64, dir, buf.as_mut_ptr(), bytes);
            if n <= 0 {
                break;
            }
            let data = core::slice::from_raw_parts(buf.as_ptr() as *const u8, n as usize);
            let mut at = 0;
            // struct linux_dirent64: ino, off, u16 reclen, u8 type, name.
            while at + 19 < data.len() {
                let len = u16::from_le_bytes([data[at + 16], data[at + 17]]) as usize;
                if len < 20 || at + len > data.len() {
                    break;
                }
                let name = &data[at + 19..at + len];
                let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
                if let Some(pid) = number(&name[..end])
                    && !f(pid)
                {
                    break 'all;
                }
                at += len;
            }
        }
        sys!(nr::CLOSE, dir);
    }
}

/// Opens a memfd with the pids of `group`, one a line.
pub fn open_list(group: i32, flags: u32) -> isize {
    // SAFETY: plain syscalls on our own buffers.
    unsafe {
        let fd = sys!(
            nr::MEMFD_CREATE,
            c"cgroup.procs".as_ptr(),
            if flags & O_CLOEXEC != 0 { 1 } else { 0 }
        );
        if is_err(fd) {
            return fd;
        }
        each_process(|pid| {
            if is_member(pid, group) {
                let mut d = [0u8; 20];
                let digits = fmt_dec(pid as u64, &mut d);
                let mut line = [b'\n'; 21];
                line[..digits.len()].copy_from_slice(digits);
                sys!(nr::WRITE, fd, line.as_ptr(), digits.len() + 1);
            }
            true
        });
        sys!(nr::LSEEK, fd, 0, 0, 0, 0);
        fd
    }
}

fn is_populated(group: i32) -> bool {
    let mut busy = false;
    each_process(|pid| {
        busy = is_member(pid, group);
        !busy
    });
    busy
}

/// Opens a memfd that says whether `group` has processes. Android 15 opens
/// it right after it signalled them, then reads, and waits for a change that
/// a memfd cannot report: the wait for them to end is here.
pub fn open_events(group: i32, flags: u32) -> isize {
    // SAFETY: plain syscalls on our own buffers.
    unsafe {
        let mut busy = is_populated(group);
        for _ in 0..25 {
            if !busy {
                break;
            }
            let t = [0isize, 10_000_000];
            sys!(nr::NANOSLEEP, t.as_ptr(), 0);
            busy = is_populated(group);
        }
        let fd = sys!(
            nr::MEMFD_CREATE,
            c"cgroup.events".as_ptr(),
            if flags & O_CLOEXEC != 0 { 1 } else { 0 }
        );
        if !is_err(fd) {
            let text: &[u8] = if busy {
                b"populated 1\nfrozen 0\n"
            } else {
                b"populated 0\nfrozen 0\n"
            };
            sys!(nr::WRITE, fd, text.as_ptr(), text.len());
            sys!(nr::LSEEK, fd, 0, 0, 0, 0);
        }
        fd
    }
}

/// Before `rmdir` of `guest` (`host` on the phone): a group's own files go
/// with it, as in the kernel, unless it still has processes.
pub fn before_rmdir(guest: &[u8], host: &[u8]) -> Result<(), isize> {
    let Some(group) = group_dir(guest) else {
        return Ok(());
    };
    let mut file = [0u8; nb_abi::PATH_MAX + 32];
    if host.len() + PROCS.len() >= file.len() {
        return Ok(());
    }
    file[..host.len()].copy_from_slice(host);
    file[host.len()..host.len() + PROCS.len()].copy_from_slice(PROCS);
    if is_populated(group) {
        return Err(-(EBUSY as isize));
    }
    // SAFETY: valid NUL-terminated path.
    unsafe { sys!(nr::UNLINKAT, AT_FDCWD, file.as_ptr(), 0) };
    Ok(())
}

/// True for a process that is there and is none of this guest's: the phone
/// runs guests, their supervisors and the app under one uid, so the kernel
/// would let a guest kill them all, and a guest that keeps the number of a
/// process long gone may name any of them.
fn is_stranger(pid: i32) -> bool {
    let path = proc_path(pid, b"/exe\0");
    let mut exe = [0u8; 512];
    // SAFETY: valid path and buffer.
    let n = unsafe {
        sys!(
            nr::READLINKAT,
            AT_FDCWD,
            path.as_ptr(),
            exe.as_mut_ptr(),
            exe.len()
        )
    };
    if n <= 0 {
        // Gone, a zombie, or not our uid: the kernel's answer is right.
        return false;
    }
    let exe = &exe[..n as usize];
    let name = split(exe).map_or(exe, |x| x.1);
    // Every guest program runs in a loader, also before its state is there.
    let loader = [
        st().loader64.as_bytes(),
        st().loader32.as_bytes(),
        st().a32.as_bytes(),
    ]
    .iter()
    .any(|l| !l.is_empty() && name.starts_with(split(l).map_or(*l, |x| x.1)));
    if !loader {
        return true;
    }
    peer_read::<ShortPath>(pid, offset_of!(ProcState, root))
        .is_some_and(|r| !r.as_bytes().is_empty() && r.as_bytes() != st().root.as_bytes())
}

/// `kill`. Everybody (-1) is accepted and ignored.
pub fn kill(n: usize, a: &[usize; 6]) -> isize {
    let pid = a[0] as i32;
    // SAFETY: no pointers.
    unsafe {
        if pid == -1 {
            return 0;
        }
        // A process group is named by its leader, which may be gone.
        let who = match pid {
            0 => sys!(nr::GETPGID, 0) as i32,
            i32::MIN => return -(ESRCH as isize),
            _ => pid.abs(),
        };
        if who != sys!(nr::GETPID) as i32 && is_stranger(who) {
            return -(ESRCH as isize);
        }
        raw(n, a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_groups() {
        assert_eq!(list_of(b"/acct/uid_10033/pid_512/cgroup.procs"), Some(512));
        assert_eq!(list_of(b"/uid_0/pid_7/cgroup.procs"), Some(7));
        assert_eq!(group_dir(b"/uid_0/pid_7"), Some(7));
        assert_eq!(events_of(b"/uid_0/pid_7/cgroup.events"), Some((7, 14)));
        assert_eq!(events_of(b"/uid_0/cgroup.events"), None);
        for p in [
            &b"/uid_0/cgroup.procs"[..],
            b"/uid_0/pid_/cgroup.procs",
            b"/uid_x/pid_7/cgroup.procs",
            b"/pid_7/cgroup.procs",
            b"/data/cgroup.procs",
        ] {
            assert_eq!(list_of(p), None);
        }
    }
}
