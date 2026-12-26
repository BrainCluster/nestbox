//! What a guest process sees as `/dev/binder`, and, with the `hwbinder`
//! profile (card B11), `/dev/hwbinder` and `/dev/vndbinder`.
//! Specs: docs/specs/binder-wire.md (SP5), binder-semantics.md (SP6).
//!
//! The driver itself runs in the supervisor (crate `nb-binder`). This module
//! only carries requests to it:
//!
//! - `open("/dev/binder")` returns a socket created by the broker, which
//!   keeps it readable while the process has work nobody waits for. That is
//!   all `poll` and `epoll` need. Its inode tells which context a
//!   descriptor belongs to.
//! - binder ioctls are trapped by request number and forwarded over a
//!   per-thread socket. The broker reads the write buffer and the transaction
//!   payload straight from this process's memory.
//! - a read-only `mmap` of that descriptor is trapped and maps the receive
//!   buffer instead: a memfd, also created by the broker, which writes
//!   incoming transactions into it.
//!
//! Each context is separate, with state of its own below (index `c` into
//! `CONTEXTS`). A second `open` of a device shares the first one's.

use crate::sys;
use crate::sys::*;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use nb_abi::bipc::*;
use nb_abi::errno::*;
use nb_abi::nr;

const AF_UNIX: u16 = 1;
const SOCK_SEQPACKET: usize = 5;
const SOCK_CLOEXEC: usize = 0o2000000;
const MSG_NOSIGNAL: usize = 0x4000;
const MSG_CMSG_CLOEXEC: usize = 0x4000_0000;
const SOL_SOCKET: i32 = 1;
const SCM_RIGHTS: i32 = 1;
const F_DUPFD: usize = 0;
const F_DUPFD_CLOEXEC: usize = 1030;
const MAP_SHARED: usize = 1;
const MAX_MAP: usize = 4 << 20;
/// The shim's own descriptors are moved up here, out of the way of guest
/// code that assumes small numbers (`select`).
const HIGH_FD: usize = 1000;

#[cfg(target_arch = "aarch64")]
const NR_FSTAT: u32 = nr::FSTAT;
#[cfg(target_arch = "arm")]
const NR_FSTAT: u32 = nr::FSTAT64;
// Index of `st_ino` in the stat buffer, in 64-bit words.
#[cfg(target_arch = "aarch64")]
const ST_INO: usize = 1;
#[cfg(target_arch = "arm")]
const ST_INO: usize = 12;

/// Number of binder contexts.
const N: usize = CONTEXTS.len();

/// Pid that owns the state below. A forked child inherits a copy and must
/// not use it.
static OWNER: AtomicI32 = AtomicI32::new(0);
static PROC_SOCK: [AtomicI32; N] = [const { AtomicI32::new(-1) }; N];
/// The receive buffer (a memfd).
static BUF_FD: [AtomicI32; N] = [const { AtomicI32::new(-1) }; N];
/// The socket the guest's binder descriptors are duplicates of, and its
/// device and inode numbers, by which such a duplicate is recognised.
static EVENT_FD: [AtomicI32; N] = [const { AtomicI32::new(-1) }; N];
static EVENT_DEV: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static EVENT_INO: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
/// Writable mapping of the receive buffer (the guest's is read-only), and
/// the guest's address of it.
static SHADOW: [AtomicUsize; N] = [const { AtomicUsize::new(0) }; N];
static SHADOW_LEN: [AtomicUsize; N] = [const { AtomicUsize::new(0) }; N];
static MAP_BASE: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static LOCK: AtomicBool = AtomicBool::new(false);

/// Per-thread connections: `tid << 32 | (fd + 1)`, open addressing.
const SLOTS: usize = 1024;
const TOMB: u64 = u64::MAX;
static THREADS: [[AtomicU64; SLOTS]; N] = [const { [const { AtomicU64::new(0) }; SLOTS] }; N];

/// Descriptors of `FDA` objects to close when their buffer is freed
/// (Linux 4.14 closes them in the receiver): `buffer offset << 32 | (fd + 1)`.
const FDA_SLOTS: usize = 512;
static FDA_FDS: [[AtomicU64; FDA_SLOTS]; N] =
    [const { [const { AtomicU64::new(0) }; FDA_SLOTS] }; N];
/// How many of them are in use: none, for everything before Android 8.
static FDA_USED: [AtomicUsize; N] = [const { AtomicUsize::new(0) }; N];

fn getpid() -> i32 {
    // SAFETY: no preconditions.
    unsafe { sys!(nr::GETPID) as i32 }
}

fn gettid() -> i32 {
    // SAFETY: no preconditions.
    unsafe { sys!(nr::GETTID) as i32 }
}

fn close(fd: i32) {
    // SAFETY: closing a descriptor this module owns.
    unsafe { sys!(nr::CLOSE, fd) };
}

fn is_err(r: isize) -> bool {
    (-4095..0).contains(&r)
}

fn lock() {
    while LOCK
        .compare_exchange_weak(false, true, Relaxed, Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
}

fn unlock() {
    LOCK.store(false, Relaxed);
}

/// Device and inode number of an open file.
fn ident(fd: i32) -> Option<(u64, u64)> {
    let mut sb = [0u64; 32];
    // SAFETY: valid buffer, large enough for either stat layout.
    let r = unsafe { sys!(NR_FSTAT, fd, sb.as_mut_ptr()) };
    (r == 0).then_some((sb[0], sb[ST_INO]))
}

/// Moves a descriptor of the shim's own out of the guest's way.
fn move_high(fd: i32) -> i32 {
    // SAFETY: duplicating a descriptor this module owns.
    let hi = unsafe { sys!(nr::FCNTL64, fd, F_DUPFD_CLOEXEC, HIGH_FD) };
    if hi >= 0 {
        close(fd);
        hi as i32
    } else {
        fd
    }
}

#[repr(C)]
struct SockaddrUn {
    family: u16,
    path: [u8; 108],
}

/// A new connection to the broker of context `c`, or a negative errno.
fn connect(c: usize) -> isize {
    let dir = st().sock_dir.as_bytes();
    let name = CONTEXTS[c].1;
    let mut addr = SockaddrUn {
        family: AF_UNIX,
        path: [0; 108],
    };
    let n = dir.len() + 1 + name.len();
    if n >= addr.path.len() {
        return -(ENAMETOOLONG as isize);
    }
    addr.path[..dir.len()].copy_from_slice(dir);
    addr.path[dir.len()] = b'/';
    addr.path[dir.len() + 1..n].copy_from_slice(name);
    // SAFETY: plain syscalls on local data.
    unsafe {
        let fd = sys!(nr::SOCKET, AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
        if fd < 0 {
            return fd;
        }
        let r = sys!(nr::CONNECT, fd, &addr as *const SockaddrUn, 2 + n + 1);
        if r < 0 {
            close(fd as i32);
            return r;
        }
        move_high(fd as i32) as isize
    }
}

fn send(sock: i32, req: &Req) -> isize {
    // SAFETY: valid buffer.
    unsafe {
        sys!(
            nr::SENDTO,
            sock,
            req as *const Req,
            core::mem::size_of::<Req>(),
            MSG_NOSIGNAL,
            0,
            0
        )
    }
}

#[repr(C)]
struct Iovec {
    base: usize,
    len: usize,
}

#[repr(C)]
struct MsgHdr {
    name: usize,
    namelen: u32,
    iov: usize,
    iovlen: usize,
    control: usize,
    controllen: usize,
    flags: i32,
}

/// `struct cmsghdr`. Its size is already a multiple of the word size, so the
/// payload follows directly.
#[repr(C)]
struct CmsgHdr {
    len: usize,
    level: i32,
    ty: i32,
}

const CMSG_HDR: usize = core::mem::size_of::<CmsgHdr>();
/// Room for the header and `MAX_FDS` descriptors, 8-byte aligned.
type Control = [u64; (24 + 4 * MAX_FDS) / 8];

/// Receives one message. Returns its length (or a negative errno) and the
/// descriptors that came with it, which are left in `ctl` after the header.
fn recv(sock: i32, buf: &mut [u8], ctl: &mut Control) -> (isize, usize) {
    let iov = Iovec {
        base: buf.as_mut_ptr() as usize,
        len: buf.len(),
    };
    let mut msg = MsgHdr {
        name: 0,
        namelen: 0,
        iov: &iov as *const Iovec as usize,
        iovlen: 1,
        control: ctl.as_mut_ptr() as usize,
        controllen: core::mem::size_of::<Control>(),
        flags: 0,
    };
    // SAFETY: valid msghdr pointing at live buffers.
    let n = unsafe { sys!(nr::RECVMSG, sock, &mut msg as *mut MsgHdr, MSG_CMSG_CLOEXEC) };
    let mut nfds = 0;
    if n >= 0 && msg.controllen >= CMSG_HDR {
        // SAFETY: the kernel wrote at least one header into ctl.
        let h = unsafe { &*(ctl.as_ptr() as *const CmsgHdr) };
        if h.level == SOL_SOCKET && h.ty == SCM_RIGHTS && h.len >= CMSG_HDR {
            nfds = (h.len - CMSG_HDR) / 4;
        }
    }
    (n, nfds)
}

/// Receives an errno and, with it, a descriptor (close-on-exec), or -1.
pub fn recv_descriptor(sock: i32) -> (i32, i32) {
    let (mut buf, mut ctl): ([u8; 4], Control) = ([0; 4], [0; _]);
    loop {
        let (n, nfds) = recv(sock, &mut buf, &mut ctl);
        if n == -(EINTR as isize) {
            continue;
        }
        let errno = if n == 4 { i32::from_le_bytes(buf) } else { 0 };
        return (errno, if nfds > 0 { ctl_fd(&ctl, 0) } else { -1 });
    }
}

/// Waits until a proxy file that just arrived is filled (nb-supervisor's
/// appfuse.rs): a regular file with the sticky bit, which the supervisor
/// holds a lock on meanwhile.
fn wait_filled(fd: i32) {
    const PENDING: u32 = 0o101600;
    const LOCK_SH: usize = 1;
    const LOCK_UN: usize = 8;
    let mut sb = [0u64; 32];
    // SAFETY: valid buffer, large enough for either stat layout; st_mode is
    // at byte 16 in both.
    unsafe {
        if sys!(NR_FSTAT, fd, sb.as_mut_ptr()) != 0 || sb[2] as u32 != PENDING {
            return;
        }
        while sys!(nr::FLOCK, fd, LOCK_SH) == -(EINTR as isize) {}
        sys!(nr::FLOCK, fd, LOCK_UN);
    }
}

fn ctl_fd(ctl: &Control, i: usize) -> i32 {
    // SAFETY: `i` is below the count `recv` returned for this buffer.
    unsafe {
        (ctl.as_ptr() as *const u8)
            .add(CMSG_HDR + 4 * i)
            .cast::<i32>()
            .read_unaligned()
    }
}

fn resp_of(buf: &[u8]) -> Resp {
    // SAFETY: callers checked the length; Resp is plain data.
    unsafe { buf.as_ptr().cast::<Resp>().read_unaligned() }
}

/// Request with an immediate answer and no payload. Returns the status.
fn simple(sock: i32, req: &Req) -> isize {
    let r = send(sock, req);
    if r < 0 {
        return r;
    }
    let mut buf = [0u8; 64];
    let mut ctl: Control = [0; _];
    loop {
        let (n, nfds) = recv(sock, &mut buf, &mut ctl);
        if n == -(EINTR as isize) {
            continue;
        }
        for i in 0..nfds {
            close(ctl_fd(&ctl, i));
        }
        if n < core::mem::size_of::<Resp>() as isize {
            return -(EBADF as isize);
        }
        return resp_of(&buf).status as isize;
    }
}

/// Forgets everything inherited from the parent across `fork`.
fn reset_inherited() {
    for c in 0..N {
        for slot in &THREADS[c] {
            let v = slot.swap(0, Relaxed);
            if v != 0 && v != TOMB {
                close((v as u32) as i32 - 1);
            }
        }
        // The parent's received descriptors stay open in the child: closing
        // them is the parent's business, as with any other descriptor.
        for slot in &FDA_FDS[c] {
            slot.store(0, Relaxed);
        }
        FDA_USED[c].store(0, Relaxed);
        for fd in [&PROC_SOCK[c], &BUF_FD[c], &EVENT_FD[c]] {
            let v = fd.swap(-1, Relaxed);
            if v >= 0 {
                close(v);
            }
        }
        SHADOW[c].store(0, Relaxed);
        SHADOW_LEN[c].store(0, Relaxed);
        MAP_BASE[c].store(0, Relaxed);
    }
}

/// The context a guest device path names, if this guest has it.
pub fn context_of_path(guest: &[u8]) -> Option<usize> {
    let c = CONTEXTS.iter().position(|(path, _)| *path == guest)?;
    (c == 0 || st().profile & nb_abi::PROFILE_HWBINDER != 0).then_some(c)
}

/// True when process `pid` (the caller) has context `c` open itself.
fn is_open(c: usize, pid: i32) -> bool {
    PROC_SOCK[c].load(Relaxed) >= 0 && OWNER.load(Relaxed) == pid
}

/// The context whose binder descriptor `fd` is a duplicate of.
fn context_of_fd(fd: i32, pid: i32) -> Option<usize> {
    if fd < 0 || !(0..N).any(|c| is_open(c, pid)) {
        return None;
    }
    let id = ident(fd)?;
    (0..N).find(|&c| {
        is_open(c, pid) && id == (EVENT_DEV[c].load(Relaxed), EVENT_INO[c].load(Relaxed))
    })
}

/// The calling thread's connection to the broker of context `c`, created
/// on first use.
fn thread_sock(c: usize, tid: i32) -> isize {
    let start = tid as usize % SLOTS;
    for k in 0..SLOTS {
        let v = THREADS[c][(start + k) % SLOTS].load(Relaxed);
        if v == 0 {
            break;
        }
        if v != TOMB && (v >> 32) as i32 == tid {
            return (v as u32) as isize - 1;
        }
    }
    let fd = connect(c);
    if fd < 0 {
        return fd;
    }
    let entry = (tid as u64) << 32 | (fd as u64 + 1);
    for k in 0..SLOTS {
        let slot = &THREADS[c][(start + k) % SLOTS];
        let v = slot.load(Relaxed);
        if (v == 0 || v == TOMB) && slot.compare_exchange(v, entry, Relaxed, Relaxed).is_ok() {
            return fd;
        }
    }
    close(fd as i32);
    -(ENOMEM as isize)
}

fn drop_thread(c: usize, tid: i32) {
    let start = tid as usize % SLOTS;
    for k in 0..SLOTS {
        let slot = &THREADS[c][(start + k) % SLOTS];
        let v = slot.load(Relaxed);
        if v == 0 {
            return;
        }
        if v != TOMB && (v >> 32) as i32 == tid {
            slot.store(TOMB, Relaxed);
            close((v as u32) as i32 - 1);
            return;
        }
    }
}

/// `open` of the device of context `c` (`context_of_path`).
pub fn open(c: usize, flags: u32) -> isize {
    lock();
    let r = open_locked(c, flags);
    unlock();
    r
}

fn open_locked(c: usize, flags: u32) -> isize {
    let pid = getpid();
    if OWNER.swap(pid, Relaxed) != pid {
        reset_inherited();
    }
    if PROC_SOCK[c].load(Relaxed) < 0 {
        let sock = connect(c);
        if sock < 0 {
            // No broker: the container was started without binder.
            return -(ENOENT as isize);
        }
        let sock = sock as i32;
        let req = Req {
            op: OP_OPEN,
            pid,
            tid: gettid(),
            ..Req::default()
        };
        let mut buf = [0u8; 64];
        let mut ctl: Control = [0; _];
        let mut got = (send(sock, &req), 0);
        while got.0 >= 0 {
            got = recv(sock, &mut buf, &mut ctl);
            if got.0 != -(EINTR as isize) {
                break;
            }
            got.0 = 0;
        }
        let (n, nfds) = got;
        // The answer carries the receive buffer and the event descriptor.
        if n < core::mem::size_of::<Resp>() as isize || resp_of(&buf).status != 0 || nfds != 2 {
            for i in 0..nfds {
                close(ctl_fd(&ctl, i));
            }
            close(sock);
            return -(ENOENT as isize);
        }
        let event = move_high(ctl_fd(&ctl, 1));
        let (dev, ino) = ident(event).unwrap_or((0, 0));
        EVENT_DEV[c].store(dev, Relaxed);
        EVENT_INO[c].store(ino, Relaxed);
        EVENT_FD[c].store(event, Relaxed);
        BUF_FD[c].store(move_high(ctl_fd(&ctl, 0)), Relaxed);
        PROC_SOCK[c].store(sock, Relaxed);
    }
    let cmd = if flags & O_CLOEXEC != 0 {
        F_DUPFD_CLOEXEC
    } else {
        F_DUPFD
    };
    // SAFETY: duplicating a descriptor this module owns.
    let fd = unsafe { sys!(nr::FCNTL64, EVENT_FD[c].load(Relaxed), cmd, 0) };
    // O_NONBLOCK makes reads with nothing to deliver fail with EAGAIN (card
    // B10). The flag belongs to the open file, which all of the process's
    // descriptors of this context share, as `fcntl(F_SETFL)` on any of them.
    const F_GETFL: usize = 3;
    const F_SETFL: usize = 4;
    const O_NONBLOCK: u32 = 0o4000;
    if fd >= 0 && flags & O_NONBLOCK != 0 {
        // SAFETY: fcntl on the descriptor just made.
        unsafe {
            let fl = sys!(nr::FCNTL64, fd, F_GETFL);
            if fl >= 0 {
                sys!(nr::FCNTL64, fd, F_SETFL, fl as usize | O_NONBLOCK as usize);
            }
        }
    }
    fd
}

/// A trapped `close`. Closing a binder descriptor wakes every thread of
/// the process that waits in the driver (the kernel driver's `flush`);
/// `app_process` relies on that to get its binder threads to exit.
///
/// # Safety
/// `a` holds the guest's `close` arguments.
pub unsafe fn close_hook(a: &[usize; 6]) -> isize {
    let fd = a[0] as i32;
    if let Some(c) = context_of_fd(fd, getpid())
        && fd != EVENT_FD[c].load(Relaxed)
    {
        let req = Req {
            op: OP_FLUSH,
            pid: getpid(),
            tid: gettid(),
            ..Req::default()
        };
        send(PROC_SOCK[c].load(Relaxed), &req);
    }
    // SAFETY: the guest's own call, unchanged.
    unsafe { raw(nr::CLOSE as usize, a) }
}

/// A trapped `mmap`, with `PROT_READ` only or `MAP_PRIVATE` only. Everything
/// except the mapping of the receive buffer passes through, or is refused by
/// `ashmem`.
///
/// # Safety
/// `a` holds the guest's `mmap` arguments.
pub unsafe fn mmap(n: u32, a: &[usize; 6]) -> isize {
    if crate::ashmem::refuses_map(a) {
        return -(EPERM as isize);
    }
    let Some(c) = context_of_fd(a[4] as i32, getpid()) else {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(n as usize, a) };
    };
    let mut b = *a;
    b[1] = a[1].min(MAX_MAP);
    // Shared, whatever the guest asked for: libbinder and libhwbinder map
    // the driver MAP_PRIVATE, which the real driver ignores (its pages are
    // its own). A private mapping of the memfd need not see what the broker
    // writes later through its own mapping.
    b[3] = (a[3] & !0xf) | MAP_SHARED;
    b[4] = BUF_FD[c].load(Relaxed) as usize;
    b[5] = 0;
    // SAFETY: the guest's own call, on the receive buffer, length clamped.
    let base = unsafe { raw(n as usize, &b) };
    // The process's second copy of libhidlbase (Android 12's media.swcodec
    // has two linker namespaces with one each) opened the device again. It
    // shares the first one's connection, and with it the buffers, whose
    // addresses are in the first mapping; its own it only unmaps.
    if is_err(base) || SHADOW[c].load(Relaxed) != 0 {
        return base;
    }
    // SAFETY: fresh shared mapping of our own memfd.
    let shadow = unsafe {
        sys::mmap(
            0,
            b[1],
            PROT_READ | PROT_WRITE,
            MAP_SHARED,
            BUF_FD[c].load(Relaxed),
            0,
        )
    };
    let tid = gettid();
    let sock = thread_sock(c, tid);
    let mut status = if is_err(shadow) { shadow } else { sock.min(0) };
    if status == 0 {
        let req = Req {
            op: OP_MAP,
            pid: getpid(),
            tid,
            euid: 0,
            // Through usize: on arm `base` is an i32, and an address above
            // 2 GiB would be sign-extended. The broker then hands out buffer
            // addresses the guest truncates, and its BC_FREE_BUFFERs never
            // match: every receive buffer leaks.
            a: [base as usize as u64, b[1] as u64, 0, 0, 0],
        };
        status = simple(sock as i32, &req);
    }
    if status != 0 {
        // SAFETY: undoing the mappings made above.
        unsafe {
            sys!(nr::MUNMAP, base, b[1]);
            if !is_err(shadow) {
                sys!(nr::MUNMAP, shadow, b[1]);
            }
        }
        return status;
    }
    SHADOW_LEN[c].store(b[1], Relaxed);
    MAP_BASE[c].store(base as usize as u64, Relaxed);
    SHADOW[c].store(shadow as usize, Relaxed);
    base
}

/// A trapped ioctl with a binder request number.
///
/// # Safety
/// `a` holds the guest's `ioctl` arguments.
pub unsafe fn ioctl(a: &[usize; 6]) -> isize {
    // With one context open (always, before Android 8) its descriptor is
    // the only binder one: no need to look at the descriptor.
    let pid = getpid();
    let open: [bool; N] = core::array::from_fn(|c| is_open(c, pid));
    let c = match open.iter().filter(|&&o| o).count() {
        0 => None,
        1 => open.iter().position(|&o| o),
        _ => context_of_fd(a[0] as i32, pid),
    };
    let Some(c) = c else {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(nr::IOCTL as usize, a) };
    };
    let cmd = a[1] as u32;
    match cmd {
        BINDER_VERSION => {
            if a[2] == 0 {
                return -(EFAULT as isize);
            }
            let v = if st().profile & nb_abi::PROFILE_BINDER7 != 0 {
                PROTOCOL_VERSION_7
            } else {
                PROTOCOL_VERSION
            };
            // SAFETY: the guest passed a `struct binder_version *`.
            unsafe { (a[2] as *mut i32).write_unaligned(v) };
            return 0;
        }
        BINDER_SET_IDLE_TIMEOUT | BINDER_SET_IDLE_PRIORITY => return 0,
        _ => {}
    }
    let tid = gettid();
    let sock = thread_sock(c, tid);
    if sock < 0 {
        return sock;
    }
    let sock = sock as i32;
    let mut req = Req {
        op: 0,
        pid,
        tid,
        euid: st().creds.euid,
        a: [0; 5],
    };
    match cmd {
        // SAFETY: the guest passed a `struct binder_write_read *`.
        BINDER_WRITE_READ => unsafe { write_read(c, sock, req, a[2] as *mut u64, a[0]) },
        // Protocol 7: the same fields, 32 bits each. The broker reads and
        // writes the commands in protocol 7 too (its `narrow` mode).
        BINDER_WRITE_READ_32 => {
            let p = a[2] as *mut u32;
            if p.is_null() {
                return -(EFAULT as isize);
            }
            // SAFETY: the guest passed a `struct binder_write_read *` of
            // six u32 values.
            let mut wide: [u64; 6] =
                core::array::from_fn(|i| unsafe { p.add(i).read_unaligned() } as u64);
            // SAFETY: `wide` is a binder_write_read of six u64 values.
            let r = unsafe { write_read(c, sock, req, wide.as_mut_ptr(), a[0]) };
            // SAFETY: as above.
            unsafe {
                p.add(1).write_unaligned(wide[1] as u32);
                p.add(4).write_unaligned(wide[4] as u32);
            }
            r
        }
        BINDER_SET_MAX_THREADS => {
            if a[2] == 0 {
                return -(EFAULT as isize);
            }
            req.op = OP_SET_MAX_THREADS;
            // SAFETY: the guest passed a `u32 *`.
            req.a[0] = unsafe { (a[2] as *const u32).read_unaligned() } as u64;
            simple(sock, &req)
        }
        // The _EXT form's object only carries scheduling flags, which the
        // driver does not apply.
        BINDER_SET_CONTEXT_MGR | BINDER_SET_CONTEXT_MGR_EXT => {
            req.op = OP_SET_CONTEXT_MGR;
            simple(sock, &req)
        }
        BINDER_THREAD_EXIT => {
            req.op = OP_THREAD_EXIT;
            let r = simple(sock, &req);
            drop_thread(c, tid);
            r
        }
        _ => -(EINVAL as isize),
    }
}

/// Sends the descriptors the broker asked for.
fn send_fds(sock: i32, mut req: Req, wanted: &[u8]) {
    let n = (wanted.len() / 4).min(MAX_FDS);
    let mut ctl: Control = [0; _];
    let base = ctl.as_mut_ptr() as *mut u8;
    // SAFETY: ctl has room for the header and MAX_FDS descriptors.
    unsafe {
        base.cast::<CmsgHdr>().write(CmsgHdr {
            len: CMSG_HDR + 4 * n,
            level: SOL_SOCKET,
            ty: SCM_RIGHTS,
        });
        core::ptr::copy_nonoverlapping(wanted.as_ptr(), base.add(CMSG_HDR), 4 * n);
    }
    req.op = OP_FDS;
    req.a = [0; 5];
    let iov = Iovec {
        base: &req as *const Req as usize,
        len: core::mem::size_of::<Req>(),
    };
    let msg = MsgHdr {
        name: 0,
        namelen: 0,
        iov: &iov as *const Iovec as usize,
        iovlen: 1,
        control: base as usize,
        // CMSG_SPACE: the data rounded to the word size, no further. A
        // 32-bit process on a 64-bit kernel (compat) takes any byte past the
        // message for the start of another header, and refuses the call
        // (EINVAL) when that one is empty: rounding to the 12-byte header
        // made 32 bytes of a 24-byte message (3 descriptors; card E9).
        controllen: CMSG_HDR + (4 * n).next_multiple_of(core::mem::size_of::<usize>()),
        flags: 0,
    };
    // SAFETY: valid msghdr pointing at live buffers.
    let r = unsafe { sys!(nr::SENDMSG, sock, &msg as *const MsgHdr, MSG_NOSIGNAL) };
    if r < 0 {
        // One of them is not an open descriptor. The broker fails the call
        // (the status is the error, for --trace-binder).
        req.a[0] = r.unsigned_abs() as u64;
        send(sock, &req);
    }
}

/// `BINDER_WRITE_READ`.
///
/// # Safety
/// `bwr` points to the guest's `struct binder_write_read` (six `u64`).
unsafe fn write_read(c: usize, sock: i32, mut req: Req, bwr: *mut u64, gfd: usize) -> isize {
    if bwr.is_null() {
        return -(EFAULT as isize);
    }
    // The guest's descriptor in non-blocking mode: a read with nothing to
    // deliver fails with EAGAIN instead of waiting (card B10).
    const F_GETFL: usize = 3;
    const O_NONBLOCK: isize = 0o4000;
    // SAFETY: fcntl on the guest's own descriptor reads its flags.
    let fl = unsafe { sys!(nr::FCNTL64, gfd, F_GETFL) };
    let nonblock = fl >= 0 && fl & O_NONBLOCK != 0;
    // SAFETY: caller contract.
    let f = |i: usize| unsafe { bwr.add(i).read_unaligned() };
    // write_size, write_consumed, write_buffer, read_size, read_consumed, read_buffer
    let (rsize, rconsumed, rbuf) = (f(3), f(4), f(5));
    let (wsize, wconsumed, wbuf) = (f(0), f(1), f(2));
    req.op = if nonblock {
        OP_WR | OP_FLAG_NONBLOCK
    } else {
        OP_WR
    };
    req.a = [f(2), f(0), f(1), rsize, rconsumed];
    // The buffers the guest frees: the driver closes the descriptors of
    // their FDA objects (Linux 4.14). They are picked out before the broker
    // frees the buffers, which it may give to another thread's transaction
    // at once, and closed after it, since the same write can send them on.
    let mut freed = false;
    if FDA_USED[c].load(Relaxed) != 0 && wconsumed < wsize && wbuf != 0 {
        // SAFETY: caller contract: the guest's write buffer holds
        // `write_size` bytes.
        let w = unsafe {
            core::slice::from_raw_parts(
                (wbuf + wconsumed) as usize as *const u8,
                (wsize - wconsumed) as usize,
            )
        };
        freed = claim_freed(c, w, req.tid);
    }
    let r = send(sock, &req);
    if r < 0 {
        return -(EBADF as isize);
    }
    let mut buf = [0u8; MAX_RESP];
    let mut ctl: Control = [0; _];
    let mut cancelled = false;
    let hdr = core::mem::size_of::<Resp>();
    let (resp, n, nfds) = loop {
        let (n, nfds) = recv(sock, &mut buf, &mut ctl);
        if n == -(EINTR as isize) {
            // A signal handler ran. The driver would return EINTR; ask the
            // broker to do the same, and keep waiting for whichever answer
            // it sends so the connection stays in step.
            if !cancelled {
                req.op = OP_CANCEL;
                send(sock, &req);
                cancelled = true;
            }
            continue;
        }
        if n < hdr as isize {
            return -(EBADF as isize);
        }
        let resp = resp_of(&buf);
        let fix_end = hdr + 4 * resp.nfix as usize;
        if fix_end > n as usize {
            return -(EBADF as isize);
        }
        if resp.status == ST_NEED_FDS {
            send_fds(sock, req, &buf[hdr..fix_end]);
            continue;
        }
        break (resp, n as usize, nfds);
    };
    let fix_end = hdr + 4 * resp.nfix as usize;
    let room = rsize.saturating_sub(rconsumed) as usize;
    let len = (resp.read_len as usize).min(n - fix_end).min(room);
    // SAFETY: caller contract: the guest's read buffer has `room` free bytes
    // after `rconsumed`.
    unsafe {
        if len > 0 {
            core::ptr::copy_nonoverlapping(
                buf.as_ptr().add(fix_end),
                (rbuf + rconsumed) as usize as *mut u8,
                len,
            );
        }
        bwr.add(1).write_unaligned(resp.write_consumed);
        bwr.add(4).write_unaligned(rconsumed + len as u64);
    }
    if freed {
        close_claimed(c, req.tid);
    }
    // Descriptors that came with a transaction: tell the guest their numbers.
    let (shadow, shadow_len) = (SHADOW[c].load(Relaxed), SHADOW_LEN[c].load(Relaxed));
    let read = &buf[fix_end..fix_end + len];
    for i in 0..nfds {
        let fd = ctl_fd(&ctl, i);
        let fix = if i < resp.nfix as usize {
            u32::from_le_bytes(buf[hdr + 4 * i..hdr + 4 * i + 4].try_into().unwrap())
        } else {
            u32::MAX
        };
        let off = (fix & !FIX_CLOSE_ON_FREE) as usize;
        if fix != u32::MAX && shadow != 0 && off.checked_add(4).is_some_and(|end| end <= shadow_len)
        {
            // SAFETY: inside the shadow mapping of the receive buffer.
            unsafe { ((shadow + off) as *mut i32).write_unaligned(fd) };
            // Not in system_server, which only passes it on, under locks.
            if req.euid != 1000 {
                wait_filled(fd);
            }
            if fix & FIX_CLOSE_ON_FREE != 0 {
                remember_fda(c, read, fd);
            }
        } else {
            close(fd);
        }
    }
    resp.status as isize
}

/// The receive-buffer offset of the transaction in read data `r` (one
/// transaction per answer, as from the driver).
fn txn_buffer(c: usize, r: &[u8]) -> Option<u32> {
    let mut pos = 0;
    while pos + 4 <= r.len() {
        let cmd = u32::from_le_bytes(r[pos..pos + 4].try_into().unwrap());
        let sz = ((cmd >> 16) & 0x3fff) as usize;
        // BR_TRANSACTION, BR_TRANSACTION_SEC_CTX, BR_REPLY: data.ptr.buffer
        // at 48.
        if matches!(cmd, 0x8040_7202 | 0x8048_7202 | 0x8040_7203) && pos + 4 + 56 <= r.len() {
            let at = pos + 4 + 48;
            let ptr = u64::from_le_bytes(r[at..at + 8].try_into().unwrap());
            return u32::try_from(ptr.wrapping_sub(MAP_BASE[c].load(Relaxed))).ok();
        }
        pos += 4 + sz;
    }
    None
}

/// Notes `fd`, of an FDA object in the transaction in `read`, for closing
/// when that buffer is freed. Without room it stays open, as before card
/// B11: a leak, not a wrong close.
fn remember_fda(c: usize, read: &[u8], fd: i32) {
    let Some(buffer) = txn_buffer(c, read) else {
        return;
    };
    let entry = (buffer as u64) << 32 | (fd as u32 as u64 + 1);
    for slot in &FDA_FDS[c] {
        if slot.compare_exchange(0, entry, Relaxed, Relaxed).is_ok() {
            FDA_USED[c].fetch_add(1, Relaxed);
            return;
        }
    }
}

/// In place of the buffer offset in `FDA_FDS`: claimed by thread `tid`.
/// Offsets stay below `MAX_MAP`, far from the top bit.
fn claim(tid: i32) -> u32 {
    1 << 31 | tid as u32
}

/// Claims for thread `tid` the FDA descriptors of the buffers that
/// `BC_FREE_BUFFER` commands in the write data `w` are about to free.
/// Returns whether there were any.
fn claim_freed(c: usize, w: &[u8], tid: i32) -> bool {
    const BC_FREE_BUFFER: u32 = 0x4008_6303;
    let base = MAP_BASE[c].load(Relaxed);
    let mut any = false;
    let mut pos = 0;
    while pos + 4 <= w.len() {
        let cmd = u32::from_le_bytes(w[pos..pos + 4].try_into().unwrap());
        let sz = ((cmd >> 16) & 0x3fff) as usize;
        if cmd == BC_FREE_BUFFER && pos + 12 <= w.len() {
            let ptr = u64::from_le_bytes(w[pos + 4..pos + 12].try_into().unwrap());
            if let Ok(buffer) = u32::try_from(ptr.wrapping_sub(base)) {
                for slot in &FDA_FDS[c] {
                    let v = slot.load(Relaxed);
                    let mine = (claim(tid) as u64) << 32 | v as u32 as u64;
                    any |= v != 0
                        && (v >> 32) as u32 == buffer
                        && slot.compare_exchange(v, mine, Relaxed, Relaxed).is_ok();
                }
            }
        }
        pos += 4 + sz;
    }
    any
}

/// Closes the descriptors thread `tid` has claimed.
fn close_claimed(c: usize, tid: i32) {
    for slot in &FDA_FDS[c] {
        let v = slot.load(Relaxed);
        if (v >> 32) as u32 == claim(tid) {
            slot.store(0, Relaxed);
            FDA_USED[c].fetch_sub(1, Relaxed);
            close((v as u32).wrapping_sub(1) as i32);
        }
    }
}
