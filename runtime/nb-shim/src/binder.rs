//! What a guest process sees as `/dev/binder`.
//! Specs: docs/specs/binder-wire.md (SP5), binder-semantics.md (SP6).
//!
//! The driver itself runs in the supervisor (crate `nb-binder`). This module
//! only carries requests to it:
//!
//! - `open("/dev/binder")` returns an eventfd created by the broker, which
//!   keeps it readable while the process has work nobody waits for. That is
//!   all `poll` and `epoll` need.
//! - binder ioctls are trapped by request number and forwarded over a
//!   per-thread socket. The broker reads the write buffer and the transaction
//!   payload straight from this process's memory.
//! - a read-only `mmap` of that descriptor is trapped and maps the receive
//!   buffer instead: a memfd, also created by the broker, which writes
//!   incoming transactions into it.
//!
//! One binder context per process: a second `open` shares the first one's.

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
const EBUSY: i32 = 16;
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

/// Pid that owns the state below. A forked child inherits a copy and must
/// not use it.
static OWNER: AtomicI32 = AtomicI32::new(0);
static PROC_SOCK: AtomicI32 = AtomicI32::new(-1);
/// The receive buffer (a memfd).
static BUF_FD: AtomicI32 = AtomicI32::new(-1);
/// The eventfd the guest's binder descriptors are duplicates of, and its
/// device and inode numbers, by which such a duplicate is recognised. All
/// eventfds share them, but no other eventfd can be mapped at all.
static EVENT_FD: AtomicI32 = AtomicI32::new(-1);
static EVENT_DEV: AtomicU64 = AtomicU64::new(0);
static EVENT_INO: AtomicU64 = AtomicU64::new(0);
/// Writable mapping of the receive buffer (the guest's is read-only).
static SHADOW: AtomicUsize = AtomicUsize::new(0);
static SHADOW_LEN: AtomicUsize = AtomicUsize::new(0);
static LOCK: AtomicBool = AtomicBool::new(false);

/// Per-thread connections: `tid << 32 | (fd + 1)`, open addressing.
const SLOTS: usize = 1024;
const TOMB: u64 = u64::MAX;
static THREADS: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];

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

/// A new connection to the broker, or a negative errno.
fn connect() -> isize {
    let dir = st().sock_dir.as_bytes();
    let mut addr = SockaddrUn {
        family: AF_UNIX,
        path: [0; 108],
    };
    let n = dir.len() + 1 + SOCK_NAME.len();
    if n >= addr.path.len() {
        return -(ENAMETOOLONG as isize);
    }
    addr.path[..dir.len()].copy_from_slice(dir);
    addr.path[dir.len()] = b'/';
    addr.path[dir.len() + 1..n].copy_from_slice(SOCK_NAME);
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
    for slot in &THREADS {
        let v = slot.swap(0, Relaxed);
        if v != 0 && v != TOMB {
            close((v as u32) as i32 - 1);
        }
    }
    for fd in [&PROC_SOCK, &BUF_FD, &EVENT_FD] {
        let v = fd.swap(-1, Relaxed);
        if v >= 0 {
            close(v);
        }
    }
    SHADOW.store(0, Relaxed);
    SHADOW_LEN.store(0, Relaxed);
}

/// True when this process has an open binder context of its own.
fn active() -> Option<i32> {
    let pid = getpid();
    (PROC_SOCK.load(Relaxed) >= 0 && OWNER.load(Relaxed) == pid).then_some(pid)
}

/// The calling thread's connection to the broker, created on first use.
fn thread_sock(tid: i32) -> isize {
    let start = tid as usize % SLOTS;
    for k in 0..SLOTS {
        let v = THREADS[(start + k) % SLOTS].load(Relaxed);
        if v == 0 {
            break;
        }
        if v != TOMB && (v >> 32) as i32 == tid {
            return (v as u32) as isize - 1;
        }
    }
    let fd = connect();
    if fd < 0 {
        return fd;
    }
    let entry = (tid as u64) << 32 | (fd as u64 + 1);
    for k in 0..SLOTS {
        let slot = &THREADS[(start + k) % SLOTS];
        let v = slot.load(Relaxed);
        if (v == 0 || v == TOMB) && slot.compare_exchange(v, entry, Relaxed, Relaxed).is_ok() {
            return fd;
        }
    }
    close(fd as i32);
    -(ENOMEM as isize)
}

fn drop_thread(tid: i32) {
    let start = tid as usize % SLOTS;
    for k in 0..SLOTS {
        let slot = &THREADS[(start + k) % SLOTS];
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

/// `open("/dev/binder")`.
pub fn open(flags: u32) -> isize {
    lock();
    let r = open_locked(flags);
    unlock();
    r
}

fn open_locked(flags: u32) -> isize {
    let pid = getpid();
    if OWNER.swap(pid, Relaxed) != pid {
        reset_inherited();
    }
    if PROC_SOCK.load(Relaxed) < 0 {
        let sock = connect();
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
        EVENT_DEV.store(dev, Relaxed);
        EVENT_INO.store(ino, Relaxed);
        EVENT_FD.store(event, Relaxed);
        BUF_FD.store(move_high(ctl_fd(&ctl, 0)), Relaxed);
        PROC_SOCK.store(sock, Relaxed);
    }
    let cmd = if flags & O_CLOEXEC != 0 {
        F_DUPFD_CLOEXEC
    } else {
        F_DUPFD
    };
    // SAFETY: duplicating a descriptor this module owns.
    unsafe { sys!(nr::FCNTL64, EVENT_FD.load(Relaxed), cmd, 0) }
}

/// A trapped `close`. Closing a binder descriptor wakes every thread of
/// the process that waits in the driver (the kernel driver's `flush`);
/// `app_process` relies on that to get its binder threads to exit.
///
/// # Safety
/// `a` holds the guest's `close` arguments.
pub unsafe fn close_hook(a: &[usize; 6]) -> isize {
    let fd = a[0] as i32;
    if fd >= 0
        && let Some(pid) = active()
        && fd != EVENT_FD.load(Relaxed)
        && ident(fd) == Some((EVENT_DEV.load(Relaxed), EVENT_INO.load(Relaxed)))
    {
        let req = Req {
            op: OP_FLUSH,
            pid,
            tid: gettid(),
            ..Req::default()
        };
        send(PROC_SOCK.load(Relaxed), &req);
    }
    // SAFETY: the guest's own call, unchanged.
    unsafe { raw(nr::CLOSE as usize, a) }
}

/// A trapped `mmap` with `PROT_READ` only. Everything except the mapping of
/// the receive buffer passes through.
///
/// # Safety
/// `a` holds the guest's `mmap` arguments.
pub unsafe fn mmap(n: u32, a: &[usize; 6]) -> isize {
    let fd = a[4] as i32;
    let ours = fd >= 0
        && active().is_some()
        && ident(fd) == Some((EVENT_DEV.load(Relaxed), EVENT_INO.load(Relaxed)));
    if !ours {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(n as usize, a) };
    }
    if SHADOW.load(Relaxed) != 0 {
        return -(EBUSY as isize);
    }
    let mut b = *a;
    b[1] = a[1].min(MAX_MAP);
    b[4] = BUF_FD.load(Relaxed) as usize;
    b[5] = 0;
    // SAFETY: the guest's own call, on the receive buffer, length clamped.
    let base = unsafe { raw(n as usize, &b) };
    if is_err(base) {
        return base;
    }
    // SAFETY: fresh shared mapping of our own memfd.
    let shadow = unsafe {
        sys::mmap(
            0,
            b[1],
            PROT_READ | PROT_WRITE,
            MAP_SHARED,
            BUF_FD.load(Relaxed),
            0,
        )
    };
    let tid = gettid();
    let sock = thread_sock(tid);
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
    SHADOW_LEN.store(b[1], Relaxed);
    SHADOW.store(shadow as usize, Relaxed);
    base
}

/// A trapped ioctl with a binder request number.
///
/// # Safety
/// `a` holds the guest's `ioctl` arguments.
pub unsafe fn ioctl(a: &[usize; 6]) -> isize {
    let Some(pid) = active() else {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(nr::IOCTL as usize, a) };
    };
    let cmd = a[1] as u32;
    match cmd {
        BINDER_VERSION => {
            if a[2] == 0 {
                return -(EFAULT as isize);
            }
            // SAFETY: the guest passed a `struct binder_version *`.
            unsafe { (a[2] as *mut i32).write_unaligned(PROTOCOL_VERSION) };
            return 0;
        }
        BINDER_SET_IDLE_TIMEOUT | BINDER_SET_IDLE_PRIORITY => return 0,
        _ => {}
    }
    let tid = gettid();
    let sock = thread_sock(tid);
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
        BINDER_WRITE_READ => unsafe { write_read(sock, req, a[2] as *mut u64) },
        BINDER_SET_MAX_THREADS => {
            if a[2] == 0 {
                return -(EFAULT as isize);
            }
            req.op = OP_SET_MAX_THREADS;
            // SAFETY: the guest passed a `u32 *`.
            req.a[0] = unsafe { (a[2] as *const u32).read_unaligned() } as u64;
            simple(sock, &req)
        }
        BINDER_SET_CONTEXT_MGR => {
            req.op = OP_SET_CONTEXT_MGR;
            simple(sock, &req)
        }
        BINDER_THREAD_EXIT => {
            req.op = OP_THREAD_EXIT;
            let r = simple(sock, &req);
            drop_thread(tid);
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
        controllen: (CMSG_HDR + 4 * n + CMSG_HDR - 1) & !(CMSG_HDR - 1),
        flags: 0,
    };
    // SAFETY: valid msghdr pointing at live buffers.
    let r = unsafe { sys!(nr::SENDMSG, sock, &msg as *const MsgHdr, MSG_NOSIGNAL) };
    if r < 0 {
        // One of them is not an open descriptor. The broker fails the call.
        req.a[0] = 1;
        send(sock, &req);
    }
}

/// `BINDER_WRITE_READ`.
///
/// # Safety
/// `bwr` points to the guest's `struct binder_write_read` (six `u64`).
unsafe fn write_read(sock: i32, mut req: Req, bwr: *mut u64) -> isize {
    if bwr.is_null() {
        return -(EFAULT as isize);
    }
    // SAFETY: caller contract.
    let f = |i: usize| unsafe { bwr.add(i).read_unaligned() };
    // write_size, write_consumed, write_buffer, read_size, read_consumed, read_buffer
    let (rsize, rconsumed, rbuf) = (f(3), f(4), f(5));
    req.op = OP_WR;
    req.a = [f(2), f(0), f(1), rsize, rconsumed];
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
    // Descriptors that came with a transaction: tell the guest their numbers.
    let (shadow, shadow_len) = (SHADOW.load(Relaxed), SHADOW_LEN.load(Relaxed));
    for i in 0..nfds {
        let fd = ctl_fd(&ctl, i);
        let off = if i < resp.nfix as usize {
            u32::from_le_bytes(buf[hdr + 4 * i..hdr + 4 * i + 4].try_into().unwrap()) as usize
        } else {
            usize::MAX
        };
        if shadow != 0 && off.checked_add(4).is_some_and(|end| end <= shadow_len) {
            // SAFETY: inside the shadow mapping of the receive buffer.
            unsafe { ((shadow + off) as *mut i32).write_unaligned(fd) };
        } else {
            close(fd);
        }
    }
    resp.status as isize
}
