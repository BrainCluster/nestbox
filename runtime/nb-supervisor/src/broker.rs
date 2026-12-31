//! The supervisor: parent of the guest, and home of the binder broker.
//! Specs: docs/specs/binder-wire.md (SP5), binder-semantics.md (SP6).
//! Cards C10 and B1-B7.
//!
//! One thread, one epoll loop. It accepts connections from the shim's binder
//! front end (`nb_shim::binder`), feeds what they send into the driver state
//! machine (`nb_binder`), and sends the answers back. Transaction payloads
//! are copied with `process_vm_readv` directly from the sender's memory into
//! the receiver's buffer, a memfd the broker created and the receiver mapped.

use nb_abi::bipc::*;
use nb_abi::{A32_ARENA, ProcState, STATE_OFFSET, ShortPath, ZONE_BASE_ARM, ZONE_BASE_ARM64};
use nb_binder::wire::{
    BC_REPLY, BC_REPLY_SG, BC_TRANSACTION, BC_TRANSACTION_SG, FDA_SIZE, OBJ_SIZE, TF_ONE_WAY,
    TR_DATA_PTR, TR_DATA_SIZE, TR_FLAGS, TR_OFFSETS_PTR, TR_OFFSETS_SIZE, TR_SIZE, TR_TARGET,
    TYPE_FD, TYPE_FDA, TYPE_PTR,
};
use nb_binder::{Binder, Host, MAX_MAP, ProcId};
use std::collections::HashMap;
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Largest write buffer the broker reads in one request. libbinder's is a
/// few hundred bytes; the rest is picked up by the caller's next ioctl.
const MAX_WRITE: usize = 1 << 20;
/// How often processes that vanished without closing their connection are
/// looked for (a forked child can keep a dead parent's sockets open).
const SWEEP_MS: i32 = 2000;

fn os_err(what: &str) -> String {
    format!("{what}: {}", io::Error::last_os_error())
}

/// Where guest memory starts in each process with a binder connection:
/// [`A32_ARENA`] for 32-bit processes translated by `nb-a32` (card Y8), 0
/// for the others. Set when a process opens binder (again after exec) and
/// forgotten when it is released.
static MEM_BASE: std::sync::Mutex<Option<HashMap<i32, u64>>> = std::sync::Mutex::new(None);

/// [`MEM_BASE`] for `pid`, found from its executable.
fn find_mem_base(pid: i32) -> u64 {
    let translated = std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|p| {
        p.file_name()
            .is_some_and(|n| n == "libnb_a32.so" || n == "nb-a32")
    });
    if translated { A32_ARENA } else { 0 }
}

fn set_mem_base(pid: i32) {
    let base = find_mem_base(pid);
    let mut m = MEM_BASE.lock().unwrap();
    let m = m.get_or_insert_with(HashMap::new);
    if base == 0 {
        m.remove(&pid);
    } else {
        m.insert(pid, base);
    }
}

fn forget_mem_base(pid: i32) {
    if let Some(m) = MEM_BASE.lock().unwrap().as_mut() {
        m.remove(&pid);
    }
}

fn mem_base(pid: i32) -> u64 {
    MEM_BASE
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&pid).copied())
        .unwrap_or(0)
}

/// Reads `buf.len()` bytes at guest address `addr` in process `pid`.
fn read_mem(pid: i32, addr: u64, buf: &mut [u8]) -> bool {
    read_host(pid, addr.wrapping_add(mem_base(pid)), buf)
}

/// Reads `buf.len()` bytes at host address `addr` in process `pid`.
fn read_host(pid: i32, addr: u64, buf: &mut [u8]) -> bool {
    let mut done = 0;
    while done < buf.len() {
        let local = libc::iovec {
            iov_base: buf[done..].as_mut_ptr().cast(),
            iov_len: buf.len() - done,
        };
        let Some(at) = addr.checked_add(done as u64) else {
            return false;
        };
        let remote = libc::iovec {
            iov_base: at as usize as *mut libc::c_void,
            iov_len: buf.len() - done,
        };
        // SAFETY: valid iovecs; the kernel validates the remote range.
        let n = unsafe { libc::process_vm_readv(pid, &local, 1, &remote, 1, 0) };
        if n <= 0 {
            return false;
        }
        done += n as usize;
    }
    true
}

/// The broker's side of one guest process's receive buffer.
struct ProcIo {
    pid: i32,
    memfd: OwnedFd,
    map: *mut u8,
    /// What the guest holds as its binder descriptor: one end of a socket
    /// pair, readable (a byte queued) while the process has work nobody is
    /// waiting for, so that `poll` and `epoll` on it behave like on the real
    /// driver. A socket, not an eventfd: every socket has an inode of its
    /// own, by which the shim tells its contexts apart (card B11).
    event: OwnedFd,
    /// The other end, which queues the byte.
    event_peer: OwnedFd,
    signalled: bool,
}

impl Drop for ProcIo {
    fn drop(&mut self) {
        // SAFETY: unmapping the mapping made in `ProcIo::new`.
        unsafe { libc::munmap(self.map.cast(), MAX_MAP) };
    }
}

impl ProcIo {
    fn set_readable(&mut self, on: bool) {
        if on == self.signalled {
            return;
        }
        self.signalled = on;
        let mut v = 1u8;
        // SAFETY: one byte to or from our own sockets, without waiting.
        unsafe {
            if on {
                libc::send(
                    self.event_peer.as_raw_fd(),
                    (&v as *const u8).cast(),
                    1,
                    libc::MSG_DONTWAIT,
                );
            } else {
                libc::recv(
                    self.event.as_raw_fd(),
                    (&mut v as *mut u8).cast(),
                    1,
                    libc::MSG_DONTWAIT,
                );
            }
        }
    }

    fn new(pid: i32) -> io::Result<ProcIo> {
        // SAFETY: plain syscalls with valid arguments; results are checked.
        unsafe {
            let fd = libc::syscall(
                libc::SYS_memfd_create,
                c"nb-binder".as_ptr(),
                libc::MFD_CLOEXEC,
            ) as i32;
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let memfd = OwnedFd::from_raw_fd(fd);
            // Sparse: pages exist only once a transaction touches them.
            if libc::ftruncate(fd, MAX_MAP as libc::off_t) != 0 {
                return Err(io::Error::last_os_error());
            }
            let map = libc::mmap(
                std::ptr::null_mut(),
                MAX_MAP,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            if map == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            let mut pair = [-1; 2];
            // Blocking: the guest's binder descriptor shares this socket's
            // file status flags, and its O_NONBLOCK is the guest's to set
            // (card B10). The broker passes MSG_DONTWAIT instead.
            if libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
                0,
                pair.as_mut_ptr(),
            ) != 0
            {
                let e = io::Error::last_os_error();
                libc::munmap(map, MAX_MAP);
                return Err(e);
            }
            Ok(ProcIo {
                pid,
                memfd,
                map: map.cast(),
                event: OwnedFd::from_raw_fd(pair[0]),
                event_peer: OwnedFd::from_raw_fd(pair[1]),
                signalled: false,
            })
        }
    }
}

#[derive(Default)]
struct Io {
    procs: HashMap<ProcId, ProcIo>,
    /// Descriptors the current sender handed over, by its own numbers.
    fds: HashMap<u32, OwnedFd>,
}

impl Host for Io {
    type Fd = OwnedFd;

    fn copy_in(&mut self, from_pid: i32, addr: u64, to: ProcId, off: usize, len: usize) -> bool {
        let Some(p) = self.procs.get(&to) else {
            return false;
        };
        if off.checked_add(len).is_none_or(|end| end > MAX_MAP) {
            return false;
        }
        // SAFETY: inside the receiver's mapping, which nothing else borrows.
        let dst = unsafe { std::slice::from_raw_parts_mut(p.map.add(off), len) };
        len == 0 || read_mem(from_pid, addr, dst)
    }

    fn buf(&mut self, p: ProcId) -> &mut [u8] {
        match self.procs.get(&p) {
            // SAFETY: the mapping is MAX_MAP bytes and lives as long as the entry.
            Some(p) => unsafe { std::slice::from_raw_parts_mut(p.map, MAX_MAP) },
            None => &mut [],
        }
    }

    fn take_fd(&mut self, fd: u32) -> Option<OwnedFd> {
        self.fds.get(&fd)?.try_clone().ok()
    }
}

enum Kind {
    New,
    Proc(ProcId),
    Thread(ProcId, i32),
}

/// An `OP_WR` that waits for the sender's descriptors.
struct Stalled {
    req: Req,
    wdata: Vec<u8>,
    need: Vec<u32>,
}

/// An `OP_WR` with a call to the context manager, waiting for one to
/// register (card Z8).
struct Held {
    fd: RawFd,
    p: ProcId,
    tid: i32,
    req: Req,
    wdata: Vec<u8>,
}

struct Conn {
    /// Held so the connection closes when the entry is dropped.
    _fd: OwnedFd,
    kind: Kind,
    stalled: Option<Stalled>,
}

enum Msg {
    Req(Req, Vec<OwnedFd>),
    Again,
    Closed,
}

fn recv_msg(fd: RawFd) -> Msg {
    let mut req = Req::default();
    let mut iov = libc::iovec {
        iov_base: (&mut req as *mut Req).cast(),
        iov_len: size_of::<Req>(),
    };
    let mut ctl = [0u64; (64 + 4 * MAX_FDS) / 8];
    // SAFETY: msghdr is plain data; all pointers reference live locals.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = ctl.as_mut_ptr().cast();
        msg.msg_controllen = size_of_val(&ctl) as _;
        let n = libc::recvmsg(fd, &mut msg, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC);
        if n < 0 {
            return match io::Error::last_os_error().raw_os_error() {
                Some(libc::EAGAIN) | Some(libc::EINTR) => Msg::Again,
                _ => Msg::Closed,
            };
        }
        if n == 0 {
            return Msg::Closed;
        }
        let mut fds = Vec::new();
        let mut c = libc::CMSG_FIRSTHDR(&msg);
        while !c.is_null() {
            if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                let count = ((*c).cmsg_len as usize).saturating_sub(libc::CMSG_LEN(0) as usize) / 4;
                let data = libc::CMSG_DATA(c).cast::<i32>();
                for i in 0..count {
                    fds.push(OwnedFd::from_raw_fd(data.add(i).read_unaligned()));
                }
            }
            c = libc::CMSG_NXTHDR(&msg, c);
        }
        if (n as usize) < size_of::<Req>() {
            return Msg::Again;
        }
        Msg::Req(req, fds)
    }
}

/// Sends one answer: header, `fix` values, `data`, and descriptors.
fn send_resp(fd: RawFd, status: i32, write_consumed: u64, fix: &[u32], data: &[u8], fds: &[RawFd]) {
    let resp = Resp {
        status,
        nfix: fix.len() as u32,
        write_consumed,
        read_len: data.len() as u32,
        _pad: 0,
    };
    let mut iov = [
        libc::iovec {
            iov_base: (&resp as *const Resp).cast_mut().cast(),
            iov_len: size_of::<Resp>(),
        },
        libc::iovec {
            iov_base: fix.as_ptr().cast_mut().cast(),
            iov_len: 4 * fix.len(),
        },
        libc::iovec {
            iov_base: data.as_ptr().cast_mut().cast(),
            iov_len: data.len(),
        },
    ];
    // SAFETY: msghdr is plain data; all pointers reference live buffers and
    // the control buffer is sized with CMSG_SPACE.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = iov.as_mut_ptr();
        msg.msg_iovlen = 3;
        let space = libc::CMSG_SPACE(4 * fds.len() as u32) as usize;
        let mut ctl = vec![0u64; space.div_ceil(8)];
        if !fds.is_empty() {
            msg.msg_control = ctl.as_mut_ptr().cast();
            msg.msg_controllen = space as _;
            let c = libc::CMSG_FIRSTHDR(&msg);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(4 * fds.len() as u32) as _;
            std::ptr::copy_nonoverlapping(
                fds.as_ptr(),
                libc::CMSG_DATA(c).cast::<i32>(),
                fds.len(),
            );
        }
        // A failure means the thread is gone; its connection closes next.
        libc::sendmsg(fd, &msg, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL);
    }
}

/// True if the write buffer `w` holds a synchronous call to handle 0 (the
/// context manager). Card Z8: such writes wait while no context manager
/// has registered yet.
fn calls_context_mgr(w: &[u8], narrow: bool) -> bool {
    let wide;
    let w = if narrow {
        wide = nb_binder::narrow::widen(w).0;
        &wide[..]
    } else {
        w
    };
    let u32at = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let mut pos = 0;
    while pos + 4 <= w.len() {
        let cmd = u32at(w, pos);
        let sz = ((cmd >> 16) & 0x3fff) as usize;
        if pos + 4 + sz > w.len() {
            break;
        }
        let arg = &w[pos + 4..pos + 4 + sz];
        pos += 4 + sz;
        if (cmd == BC_TRANSACTION || cmd == BC_TRANSACTION_SG)
            && arg.len() >= TR_SIZE
            && u32at(arg, TR_TARGET) == 0
            && u32at(arg, TR_FLAGS) & TF_ONE_WAY == 0
        {
            return true;
        }
    }
    false
}

/// Descriptor numbers named by `BINDER_TYPE_FD` objects in the transactions
/// of a write buffer. The broker has to ask the sender for them before the
/// state machine can run. `narrow`: protocol 7 (card E4), whose commands
/// are read widened and whose offsets are `u32` values.
fn scan_fds(pid: i32, w: &[u8], narrow: bool) -> Vec<u32> {
    let u64at = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let wide;
    let w = if narrow {
        wide = nb_binder::narrow::widen(w).0;
        &wide[..]
    } else {
        w
    };
    let entry = if narrow { 4 } else { 8 };
    let off_at = |b: &[u8]| {
        if narrow {
            u32::from_le_bytes(b[..4].try_into().unwrap()) as u64
        } else {
            u64at(b, 0)
        }
    };
    let mut need = Vec::new();
    let mut pos = 0;
    while pos + 4 <= w.len() {
        let cmd = u32::from_le_bytes(w[pos..pos + 4].try_into().unwrap());
        let sz = ((cmd >> 16) & 0x3fff) as usize;
        if pos + 4 + sz > w.len() {
            break;
        }
        let arg = &w[pos + 4..pos + 4 + sz];
        pos += 4 + sz;
        if cmd == BC_TRANSACTION_SG || cmd == BC_REPLY_SG {
            scan_sg_fds(pid, arg, &mut need);
            continue;
        }
        if cmd != BC_TRANSACTION && cmd != BC_REPLY {
            continue;
        }
        let n = (u64at(arg, TR_OFFSETS_SIZE) / entry as u64) as usize;
        if n == 0 || n > MAX_MAP / 8 {
            continue;
        }
        let mut offs = vec![0u8; n * entry];
        if !read_mem(pid, u64at(arg, TR_OFFSETS_PTR), &mut offs) {
            continue;
        }
        let data = u64at(arg, TR_DATA_PTR).wrapping_add(mem_base(pid));
        // The first 16 bytes of every object: type, flags, handle.
        let mut heads = vec![0u8; n * 16];
        for (chunk, head) in offs.chunks(entry * 512).zip(heads.chunks_mut(16 * 512)) {
            let remote: Vec<libc::iovec> = chunk
                .chunks(entry)
                .map(|o| libc::iovec {
                    iov_base: data.wrapping_add(off_at(o)) as usize as *mut libc::c_void,
                    iov_len: 16,
                })
                .collect();
            let local = libc::iovec {
                iov_base: head.as_mut_ptr().cast(),
                iov_len: head.len(),
            };
            // SAFETY: valid iovecs; the kernel validates the remote ranges.
            // A short read leaves zeroes, which are not descriptor objects.
            unsafe {
                libc::process_vm_readv(pid, &local, 1, remote.as_ptr(), remote.len() as _, 0)
            };
        }
        for h in heads.chunks(16) {
            let fd = u64at(h, 8) as u32;
            if u32::from_le_bytes(h[..4].try_into().unwrap()) == TYPE_FD
                && !need.contains(&fd)
                && need.len() < MAX_FDS
            {
                need.push(fd);
            }
        }
    }
    need
}

/// The descriptors of an `_SG` transaction (Linux 4.14): `FD` objects, and
/// the arrays of `FDA` objects, which lie in the buffer of a `PTR` object.
/// The data is read whole: objects differ in size, and an `FDA` names its
/// parent by index.
fn scan_sg_fds(pid: i32, arg: &[u8], need: &mut Vec<u32>) {
    let u64at = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let u32at = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let n = (u64at(arg, TR_OFFSETS_SIZE) / 8) as usize;
    let dsz = u64at(arg, TR_DATA_SIZE) as usize;
    if n == 0 || n > MAX_MAP / 8 || dsz > MAX_MAP {
        return;
    }
    let mut offs = vec![0u8; n * 8];
    let mut data = vec![0u8; dsz];
    if !read_mem(pid, u64at(arg, TR_OFFSETS_PTR), &mut offs)
        || !read_mem(pid, u64at(arg, TR_DATA_PTR), &mut data)
    {
        return;
    }
    let add = |fd: u32, need: &mut Vec<u32>| {
        if !need.contains(&fd) && need.len() < MAX_FDS {
            need.push(fd);
        }
    };
    let objs: Vec<usize> = offs.chunks(8).map(|o| u64at(o, 0) as usize).collect();
    for &o in &objs {
        if o.checked_add(OBJ_SIZE).is_none_or(|e| e > dsz) {
            continue;
        }
        match u32at(&data, o) {
            TYPE_FD => add(u64at(&data, o + 8) as u32, need),
            TYPE_FDA if o + FDA_SIZE <= dsz => {
                let (num, parent, poff) = (
                    u64at(&data, o + 8) as usize,
                    u64at(&data, o + 16) as usize,
                    u64at(&data, o + 24),
                );
                let Some(&po) = objs.get(parent) else {
                    continue;
                };
                if num == 0
                    || num > MAX_FDS
                    || po.checked_add(16).is_none_or(|e| e > dsz)
                    || u32at(&data, po) != TYPE_PTR
                {
                    continue;
                }
                let mut fds = vec![0u8; num * 4];
                if read_mem(pid, u64at(&data, po + 8).wrapping_add(poff), &mut fds) {
                    for f in fds.chunks(4) {
                        add(u32at(f, 0), need);
                    }
                }
            }
            _ => {}
        }
    }
}

/// One binder context (card B11): `/dev/binder`, `/dev/hwbinder` or
/// `/dev/vndbinder`, each a driver of its own.
struct Broker {
    listener: RawFd,
    core: Binder<OwnedFd>,
    io: Io,
    ep: RawFd,
    conns: HashMap<RawFd, Conn>,
    by_pid: HashMap<i32, ProcId>,
    threads: HashMap<(ProcId, i32), RawFd>,
    /// A context manager has registered in this context at least once.
    ctx_seen: bool,
    /// Writes that call the context manager before it first registered.
    /// The kernel answers them `BR_DEAD_REPLY`, and libbinder then sleeps a
    /// second before it asks again; with zygote starting in a fraction of a
    /// second here, `system_server` could look for `healthd`'s service
    /// before `healthd` had published it, and died (card Z8). Holding them
    /// looks to the caller like a slow ioctl.
    held: Vec<Held>,
}

impl Broker {
    fn watch(&self, fd: RawFd) {
        let mut ev = libc::epoll_event {
            events: libc::EPOLLIN as u32,
            u64: fd as u64,
        };
        // SAFETY: valid epoll descriptor and event.
        unsafe { libc::epoll_ctl(self.ep, libc::EPOLL_CTL_ADD, fd, &mut ev) };
    }

    fn accept(&mut self, listener: RawFd) {
        loop {
            // SAFETY: accepting on our own listening socket.
            let fd = unsafe {
                libc::accept4(
                    listener,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                )
            };
            if fd < 0 {
                return;
            }
            self.watch(fd);
            self.conns.insert(
                fd,
                Conn {
                    // SAFETY: a descriptor accept4 just returned.
                    _fd: unsafe { OwnedFd::from_raw_fd(fd) },
                    kind: Kind::New,
                    stalled: None,
                },
            );
        }
    }

    /// Sends every answer the state machine has produced.
    fn deliver(&mut self) {
        for c in self.core.take_completions() {
            if self.core.trace {
                self.trace_delivery(c.proc, c.tid, &c.data);
            }
            let Some(&fd) = self.threads.get(&(c.proc, c.tid)) else {
                continue;
            };
            let fix: Vec<u32> = c.fds.iter().map(|f| f.0).collect();
            let fds: Vec<RawFd> = c.fds.iter().map(|f| f.1.as_raw_fd()).collect();
            send_resp(fd, c.status, c.write_consumed, &fix, &c.data, &fds);
        }
    }

    /// With `--trace-binder`: the offsets of each transaction as the
    /// receiver will find them.
    fn trace_delivery(&mut self, p: ProcId, tid: i32, d: &[u8]) {
        let base = self.core.map_base(p);
        let mut cmds = Vec::new();
        let mut q = 0;
        while q + 4 <= d.len() {
            let cmd = u32::from_le_bytes(d[q..q + 4].try_into().unwrap());
            cmds.push(format!("{:x}", cmd & 0xff));
            q += 4 + ((cmd >> 16) & 0x3fff) as usize;
        }
        if !cmds.is_empty() {
            eprintln!(
                "binder:   read {}:{tid} [{}]",
                self.core.pid_of(p).unwrap_or(0),
                cmds.join(" ")
            );
        }
        let mut pos = 0;
        while pos + 4 <= d.len() {
            let cmd = u32::from_le_bytes(d[pos..pos + 4].try_into().unwrap());
            let sz = ((cmd >> 16) & 0x3fff) as usize;
            if matches!(cmd, 0x8040_7202 | 0x8048_7202 | 0x8040_7203) && pos + 4 + 64 <= d.len() {
                let a = &d[pos + 4..pos + 4 + 64];
                let u = |i: usize| u64::from_le_bytes(a[i..i + 8].try_into().unwrap());
                let (osz, optr) = (u(40) as usize, u(56));
                if osz > 0 {
                    let mem = self.io.buf(p);
                    let at = optr.wrapping_sub(base) as usize;
                    let v: Vec<u64> = (0..osz / 8)
                        .filter_map(|i| mem.get(at + i * 8..at + i * 8 + 8))
                        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
                        .collect();
                    eprintln!(
                        "binder:   deliver to {}:{tid} buf {:#x} data {} -> {v:?}",
                        self.core.pid_of(p).unwrap_or(0),
                        u(48).wrapping_sub(base),
                        u(32)
                    );
                }
            }
            pos += 4 + sz;
        }
    }

    fn release_proc(&mut self, p: ProcId) {
        self.core.release(p);
        if let Some(io) = self.io.procs.remove(&p)
            && self.by_pid.get(&io.pid) == Some(&p)
        {
            self.by_pid.remove(&io.pid);
            forget_mem_base(io.pid);
        }
        self.deliver();
        // Thread connections of a dead process close by themselves; until
        // then they must not receive anything.
        self.threads.retain(|k, _| k.0 != p);
        self.held.retain(|h| h.p != p);
    }

    fn close(&mut self, fd: RawFd) {
        let Some(conn) = self.conns.remove(&fd) else {
            return;
        };
        self.held.retain(|h| h.fd != fd);
        match conn.kind {
            Kind::New => {}
            Kind::Proc(p) => self.release_proc(p),
            Kind::Thread(p, tid) => {
                if self.threads.get(&(p, tid)) == Some(&fd) {
                    self.threads.remove(&(p, tid));
                    self.core.thread_exit(p, tid);
                    self.deliver();
                }
            }
        }
    }

    fn on_readable(&mut self, fd: RawFd) {
        match recv_msg(fd) {
            Msg::Again => {}
            Msg::Closed => self.close(fd),
            Msg::Req(req, fds) => self.handle(fd, req, fds),
        }
        self.update_poll();
    }

    /// Brings the binder descriptors of the processes whose queues changed
    /// in line with what the state machine says `poll` should report.
    fn update_poll(&mut self) {
        for p in self.core.take_touched() {
            if let Some(io) = self.io.procs.get_mut(&p) {
                io.set_readable(self.core.poll_ready(p));
            }
        }
    }

    fn handle(&mut self, fd: RawFd, req: Req, fds: Vec<OwnedFd>) {
        let Some(conn) = self.conns.get_mut(&fd) else {
            return;
        };
        if let Kind::New = conn.kind {
            if req.op == OP_OPEN {
                // A pid that opens again (after exec) starts from nothing.
                if let Some(old) = self.by_pid.remove(&req.pid) {
                    self.release_proc(old);
                }
                set_mem_base(req.pid);
                match ProcIo::new(req.pid) {
                    Ok(io) => {
                        let p = self.core.open(req.pid);
                        send_resp(
                            fd,
                            0,
                            0,
                            &[],
                            &[],
                            &[io.memfd.as_raw_fd(), io.event.as_raw_fd()],
                        );
                        self.io.procs.insert(p, io);
                        self.by_pid.insert(req.pid, p);
                        self.conns.get_mut(&fd).unwrap().kind = Kind::Proc(p);
                    }
                    Err(e) => {
                        eprintln!("nb-run: binder buffer for pid {}: {e}", req.pid);
                        send_resp(fd, -libc::ENOMEM, 0, &[], &[], &[]);
                    }
                }
                return;
            }
            let Some(&p) = self.by_pid.get(&req.pid) else {
                send_resp(fd, -libc::EINVAL, 0, &[], &[], &[]);
                return;
            };
            conn.kind = Kind::Thread(p, req.tid);
            self.threads.insert((p, req.tid), fd);
        }
        if let Kind::Proc(p) = self.conns[&fd].kind
            && req.op == OP_FLUSH
        {
            self.core.wake_threads(p);
            self.deliver();
            return;
        }
        let Kind::Thread(p, tid) = self.conns[&fd].kind else {
            return;
        };
        let a = req.a;
        match req.op & !OP_FLAG_NONBLOCK {
            OP_MAP => {
                let st = self.core.set_map(p, a[0], a[1] as usize);
                send_resp(fd, st, 0, &[], &[], &[]);
            }
            OP_SET_MAX_THREADS => {
                let st = self.core.set_max_threads(p, tid, a[0] as u32);
                send_resp(fd, st, 0, &[], &[], &[]);
            }
            OP_SET_CONTEXT_MGR => {
                let st = self.core.set_context_mgr(p, tid);
                send_resp(fd, st, 0, &[], &[], &[]);
                if st == 0 && !self.ctx_seen {
                    self.ctx_seen = true;
                    for h in std::mem::take(&mut self.held) {
                        if self.threads.get(&(h.p, h.tid)) == Some(&h.fd) {
                            self.write_read(h.p, h.tid, &h.req, &h.wdata);
                        }
                    }
                }
            }
            OP_THREAD_EXIT => {
                self.core.thread_exit(p, tid);
                send_resp(fd, 0, 0, &[], &[], &[]);
                self.deliver();
            }
            OP_CANCEL => {
                if let Some(i) = self.held.iter().position(|h| h.fd == fd) {
                    // Interrupted while held: nothing was consumed.
                    let h = self.held.remove(i);
                    send_resp(fd, -libc::EINTR, h.req.a[2], &[], &[], &[]);
                    return;
                }
                self.core.cancel(p, tid);
                self.deliver();
            }
            OP_WR => {
                let Some(pid) = self.core.pid_of(p) else {
                    send_resp(fd, -libc::EINVAL, a[2], &[], &[], &[]);
                    return;
                };
                let len = (a[1].saturating_sub(a[2]) as usize).min(MAX_WRITE);
                let mut wdata = vec![0u8; len];
                if len > 0 && !read_mem(pid, a[0].wrapping_add(a[2]), &mut wdata) {
                    send_resp(fd, -libc::EFAULT, a[2], &[], &[], &[]);
                    return;
                }
                let need = scan_fds(pid, &wdata, self.core.narrow);
                if self.core.trace && !need.is_empty() {
                    eprintln!("binder:   {pid}:{tid} needs fds {need:?}");
                }
                if need.is_empty() {
                    if !self.ctx_seen
                        && req.op & OP_FLAG_NONBLOCK == 0
                        && calls_context_mgr(&wdata, self.core.narrow)
                    {
                        if self.core.trace {
                            eprintln!("binder:   {pid}:{tid} waits for the context manager");
                        }
                        self.held.push(Held {
                            fd,
                            p,
                            tid,
                            req,
                            wdata,
                        });
                        return;
                    }
                    self.write_read(p, tid, &req, &wdata);
                } else {
                    send_resp(fd, ST_NEED_FDS, 0, &need, &[], &[]);
                    self.conns.get_mut(&fd).unwrap().stalled = Some(Stalled { req, wdata, need });
                }
            }
            OP_FDS => {
                let Some(st) = self.conns.get_mut(&fd).unwrap().stalled.take() else {
                    return;
                };
                if self.core.trace {
                    eprintln!(
                        "binder:   fds {:?}: {} came, status {}",
                        st.need,
                        fds.len(),
                        a[0]
                    );
                }
                if a[0] == 0 {
                    self.io.fds = st.need.iter().copied().zip(fds).collect();
                }
                self.write_read(p, tid, &st.req, &st.wdata);
            }
            _ => send_resp(fd, -libc::EINVAL, 0, &[], &[], &[]),
        }
    }

    fn write_read(&mut self, p: ProcId, tid: i32, req: &Req, wdata: &[u8]) {
        let a = req.a;
        self.core.write_read(
            &mut self.io,
            p,
            tid,
            req.euid,
            wdata,
            a[2],
            a[3] as usize,
            a[4] as usize,
        );
        if req.op & OP_FLAG_NONBLOCK != 0 {
            // Nothing to read now: the driver's -EAGAIN (card B10).
            self.core.cancel_with(p, tid, -libc::EAGAIN);
        }
        self.io.fds.clear();
        self.deliver();
    }

    /// Releases processes that died while something else kept their
    /// connection open.
    fn sweep(&mut self) {
        let dead: Vec<ProcId> = self
            .io
            .procs
            .iter()
            .filter(|(_, io)| !alive(io.pid))
            .map(|(p, _)| *p)
            .collect();
        for p in dead {
            self.release_proc(p);
        }
        self.update_poll();
    }
}

/// False for a process that no longer exists or is a zombie.
fn alive(pid: i32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    // "pid (comm) S ...": the state follows the last ')'.
    !matches!(
        stat.rsplit_once(')')
            .and_then(|x| x.1.trim_start().chars().next()),
        Some('Z') | Some('X') | None
    )
}

/// The container root recorded in the state area of guest process `pid`.
pub(crate) fn guest_root_of(pid: i32) -> Option<Vec<u8>> {
    let off = (STATE_OFFSET + std::mem::offset_of!(ProcState, root)) as u64;
    let mut raw = [0u8; size_of::<ShortPath>()];
    // A translated 32-bit process has its state in nb-a32's arena (card Y8);
    // a native 32-bit one cannot have anything above 4 GiB.
    for base in [ZONE_BASE_ARM64, A32_ARENA + ZONE_BASE_ARM, ZONE_BASE_ARM] {
        if read_host(pid, base + off, &mut raw) {
            let len = (u16::from_le_bytes([raw[0], raw[1]]) as usize).min(raw.len() - 2);
            return Some(raw[2..2 + len].to_vec());
        }
    }
    None
}

/// Kills every process of the container rooted at `root`.
fn kill_guest(root: &Path) {
    let me = std::process::id() as i32;
    for _ in 0..20 {
        let mut found = 0;
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return;
        };
        for e in dir.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else {
                continue;
            };
            if pid != me
                && alive(pid)
                && guest_root_of(pid).as_deref() == Some(root.as_os_str().as_bytes())
            {
                // SAFETY: signalling a process of this container.
                unsafe { libc::kill(pid, libc::SIGKILL) };
                found += 1;
            }
        }
        // SAFETY: reaping our own children.
        while unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}
        if found == 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Becomes the supervisor of a new guest.
///
/// Returns `Ok(())` in a forked child that is to become the guest's first
/// process. The caller (the parent) never returns: it runs the broker until
/// the first process exits or a termination signal arrives, then kills what
/// is left of the guest and exits.
/// A listening, non-blocking unix socket of type `kind` bound to `path`.
fn listen_at(path: &Path, kind: libc::c_int) -> Result<RawFd, String> {
    let cpath = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: plain syscalls with valid arguments; results are checked.
    unsafe {
        let listener = libc::socket(
            libc::AF_UNIX,
            kind | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        );
        if listener < 0 {
            return Err(os_err("socket"));
        }
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        addr.sun_family = libc::AF_UNIX as _;
        let bytes = cpath.as_bytes_with_nul();
        if bytes.len() > addr.sun_path.len() {
            return Err(format!("socket path too long: {}", path.display()));
        }
        for (d, s) in addr.sun_path.iter_mut().zip(bytes) {
            *d = *s as _;
        }
        let len =
            (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len()) as libc::socklen_t;
        if libc::bind(listener, (&addr as *const libc::sockaddr_un).cast(), len) != 0 {
            return Err(os_err("bind"));
        }
        if libc::listen(listener, 256) != 0 {
            return Err(os_err("listen"));
        }
        Ok(listener)
    }
}

/// `gpu`: guest GL connections go to the renderer in the app
/// (`gfpipe`), which connects to `run/gl`. `display`: the guest's screen,
/// which sizes the framebuffer (card K8).
///
/// `hwbinder`: the guest also has `/dev/hwbinder` and `/dev/vndbinder`
/// (Android 8 and later, the `hwbinder` profile).
///
/// `sensors`: the phone's motion sensors the app delivers on `run/sensors`
/// (`nb_abi::devipc::sensors` kinds; 0 without the app), and how the
/// guest's sensors HAL numbers them.
///
/// `gps`: a simulated position and the guest's API level for the guest's
/// `qemud:gps` pipe (`gps`), `None` without a position.
#[allow(clippy::too_many_arguments)]
pub fn supervise(
    dir: &Path,
    trace_binder: bool,
    gpu: bool,
    display: nb_abi::devipc::Display,
    hwbinder: bool,
    compat: crate::profile::Compat,
    sdcard: Option<&Path>,
    block_ads: bool,
    sensors: u32,
    sensor_layout: crate::sensors::Layout,
    gps: Option<crate::gps::Gps>,
) -> Result<(), String> {
    let run = dir.join("run");
    std::fs::create_dir_all(&run).map_err(|e| format!("create {}: {e}", run.display()))?;
    let ncontexts = if hwbinder { CONTEXTS.len() } else { 1 };
    let mut sock_paths: Vec<PathBuf> = Vec::new();
    // A supervisor that was killed outright left its guest's processes behind.
    // They must not share the data with the new guest.
    kill_guest(&dir.join("root"));
    let mut listeners: Vec<RawFd> = Vec::new();
    for (_, name) in &CONTEXTS[..ncontexts] {
        let path = run.join(std::ffi::OsStr::from_bytes(name));
        let _ = std::fs::remove_file(&path);
        listeners.push(listen_at(&path, libc::SOCK_SEQPACKET)?);
        sock_paths.push(path);
    }
    // Leftovers of a boot with more contexts.
    for (_, name) in &CONTEXTS[ncontexts..] {
        let _ = std::fs::remove_file(run.join(std::ffi::OsStr::from_bytes(name)));
    }
    let pipe_path = run.join("pipe");
    let _ = std::fs::remove_file(&pipe_path);
    let pipe_listener = listen_at(&pipe_path, libc::SOCK_STREAM)?;
    let dev_path = run.join(std::ffi::OsStr::from_bytes(nb_abi::devipc::DEV_SOCK));
    let host_path = run.join(std::ffi::OsStr::from_bytes(nb_abi::devipc::HOST_SOCK));
    let _ = std::fs::remove_file(&dev_path);
    let _ = std::fs::remove_file(&host_path);
    let dev_listener = listen_at(&dev_path, libc::SOCK_SEQPACKET)?;
    let gl_path = run.join("gl");
    let _ = std::fs::remove_file(&gl_path);
    let gl_listener = if gpu {
        listen_at(&gl_path, libc::SOCK_SEQPACKET)?
    } else {
        -1
    };
    let host_listener = listen_at(&host_path, libc::SOCK_SEQPACKET)?;
    let audio_path = run.join(std::ffi::OsStr::from_bytes(nb_abi::devipc::AUDIO_SOCK));
    let _ = std::fs::remove_file(&audio_path);
    let audio_listener = listen_at(&audio_path, libc::SOCK_SEQPACKET)?;
    let mic_path = run.join(std::ffi::OsStr::from_bytes(nb_abi::devipc::MIC_SOCK));
    let _ = std::fs::remove_file(&mic_path);
    let mic_listener = listen_at(&mic_path, libc::SOCK_SEQPACKET)?;
    let clip_path = run.join(std::ffi::OsStr::from_bytes(nb_abi::devipc::CLIP_SOCK));
    let _ = std::fs::remove_file(&clip_path);
    let clip_listener = listen_at(&clip_path, libc::SOCK_SEQPACKET)?;
    let sensors_path = run.join(std::ffi::OsStr::from_bytes(nb_abi::devipc::SENSORS_SOCK));
    let _ = std::fs::remove_file(&sensors_path);
    let sensors_listener = listen_at(&sensors_path, libc::SOCK_SEQPACKET)?;
    // Host GPS (gps.md): the phone's location arrives from the app on
    // run/gps. Only a host-mode GPS reads it.
    let gps_host = gps.as_ref().and_then(|g| match &g.source {
        crate::gps::Source::Host(h) => Some(h.clone()),
        crate::gps::Source::Fixed(_) => None,
    });
    let gps_path = run.join(std::ffi::OsStr::from_bytes(nb_abi::devipc::GPS_SOCK));
    let _ = std::fs::remove_file(&gps_path);
    let gps_listener = if gps_host.is_some() {
        listen_at(&gps_path, libc::SOCK_SEQPACKET)?
    } else {
        -1
    };
    let net = crate::netsvc::Listeners::bind(
        &run,
        &dir.join("log"),
        &dir.join("root"),
        compat.legacy_addrinfo,
        compat.legacy_ethernet,
        sdcard,
        block_ads,
    )?;
    let jdwp = if compat.jdwp {
        crate::gfpipe::jdwp_socket()
    } else {
        -1
    };
    // SAFETY: plain syscalls with valid arguments; results are checked.
    let (sfd, child) = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGCHLD, libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        libc::sigprocmask(libc::SIG_BLOCK, &set, &mut old);
        let sfd = libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK);
        if sfd < 0 {
            return Err(os_err("signalfd"));
        }
        // Orphaned guest processes become our children, so none escapes.
        libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0);
        // If whoever started us dies (the app's :vm process, host-ipc.md
        // section 1), stop the guest as for a stop request. The signal is
        // already blocked, so it lands in the signalfd. Note: it fires when
        // the parent *thread* exits; the app starts us from a thread that
        // lives as long as its process.
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM, 0, 0, 0);
        if libc::getppid() == 1 {
            return Err("the parent process is already gone".into());
        }

        // A uniprocessor ROM runs on one CPU (card E4, cpupin).
        let cpu = if compat.uniprocessor {
            crate::cpupin::pick()
        } else {
            None
        };
        let child = libc::fork();
        if child < 0 {
            return Err(os_err("fork"));
        }
        if child == 0 {
            libc::sigprocmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
            for &l in &listeners {
                libc::close(l);
            }
            libc::close(pipe_listener);
            libc::close(dev_listener);
            if gl_listener >= 0 {
                libc::close(gl_listener);
            }
            libc::close(host_listener);
            libc::close(audio_listener);
            libc::close(mic_listener);
            libc::close(clip_listener);
            libc::close(sensors_listener);
            if gps_listener >= 0 {
                libc::close(gps_listener);
            }
            if jdwp >= 0 {
                crate::gfpipe::jdwp_listen(jdwp);
                libc::close(jdwp);
            }
            net.close();
            libc::close(sfd);
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0);
            if let Some(c) = cpu {
                crate::cpupin::pin_self(c);
            }
            return Ok(());
        }
        if let Some(c) = cpu {
            eprintln!("nb-run: the guest runs on CPU {c} (uniprocessor ROM)");
            crate::cpupin::keep(child, dir.join("root"), c);
        }
        (sfd, child)
    };

    // SAFETY: no preconditions.
    let ep = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
    let mut ctxs: Vec<Broker> = listeners
        .iter()
        .map(|&listener| {
            let mut b = Broker {
                listener,
                core: Binder::new(),
                io: Io::default(),
                ep,
                conns: HashMap::new(),
                by_pid: HashMap::new(),
                threads: HashMap::new(),
                ctx_seen: false,
                held: Vec::new(),
            };
            b.core.trace = trace_binder;
            b.core.narrow = compat.binder7;
            b.watch(listener);
            b
        })
        .collect();
    let b = &ctxs[0];
    b.watch(sfd);
    let motion = crate::sensors::Sensors::new(sensors_listener, sensors, sensor_layout, ep);
    let mut pipes = crate::gfpipe::Hub::new(
        pipe_listener,
        gl_listener,
        clip_listener,
        motion,
        ep,
        dir.join("run"),
    );
    pipes.gps = gps;
    if jdwp >= 0 {
        pipes.serve_jdwp(jdwp);
    }
    pipes.gps_host = gps_host.map(|h| crate::gps::HostListener::new(gps_listener, ep, h));
    pipes.trace = trace_binder;
    pipes.clip.trace = trace_binder;
    pipes.sensors.trace = trace_binder;
    pipes.sensors.first_reading = compat.first_reading;
    let mut devs = crate::devhub::DevHub::new(
        dev_listener,
        host_listener,
        audio_listener,
        mic_listener,
        ep,
        display,
        compat.eac_rate,
        Some(&dir.join("log")),
    )?;
    // Threads only now, in the parent: the guest's process was forked
    // from a single-threaded one.
    net.serve();

    let root = dir.join("root");
    let finish = |code: i32| -> ! {
        kill_guest(&root);
        for p in &sock_paths {
            let _ = std::fs::remove_file(p);
        }
        let _ = std::fs::remove_file(&pipe_path);
        let _ = std::fs::remove_file(&dev_path);
        let _ = std::fs::remove_file(&gl_path);
        let _ = std::fs::remove_file(&host_path);
        let _ = std::fs::remove_file(&audio_path);
        let _ = std::fs::remove_file(&gps_path);
        std::process::exit(code)
    };
    let mut last_sweep = std::time::Instant::now();
    loop {
        // SAFETY: epoll_event is plain data.
        let mut evs: [libc::epoll_event; 64] = unsafe { std::mem::zeroed() };
        // SAFETY: valid buffer of 64 events.
        let n = unsafe { libc::epoll_wait(ep, evs.as_mut_ptr(), 64, SWEEP_MS) };
        for ev in evs.iter().take(n.max(0) as usize) {
            let fd = ev.u64 as RawFd;
            if let Some(b) = ctxs.iter_mut().find(|b| b.listener == fd) {
                b.accept(fd);
            } else if fd == sfd {
                loop {
                    // SAFETY: signalfd_siginfo is plain data; valid buffer.
                    let mut si: libc::signalfd_siginfo = unsafe { std::mem::zeroed() };
                    let r = unsafe {
                        libc::read(
                            sfd,
                            (&mut si as *mut libc::signalfd_siginfo).cast(),
                            size_of_val(&si),
                        )
                    };
                    if r != size_of_val(&si) as isize {
                        break;
                    }
                    if si.ssi_signo != libc::SIGCHLD as u32 {
                        finish(128 + si.ssi_signo as i32);
                    }
                }
                loop {
                    let mut status = 0;
                    // SAFETY: reaping our own children.
                    let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
                    if pid <= 0 {
                        break;
                    }
                    if pid == child {
                        let code = if libc::WIFEXITED(status) {
                            libc::WEXITSTATUS(status)
                        } else {
                            128 + libc::WTERMSIG(status)
                        };
                        eprintln!("nb-run: the guest's first process exited ({code})");
                        finish(code);
                    }
                }
            } else if !pipes.on_readable(fd)
                && !devs.on_readable(fd)
                && let Some(b) = ctxs.iter_mut().find(|b| b.conns.contains_key(&fd))
            {
                b.on_readable(fd);
            }
        }
        if last_sweep.elapsed().as_millis() as i32 >= SWEEP_MS {
            for b in &mut ctxs {
                b.sweep();
            }
            last_sweep = std::time::Instant::now();
        }
    }
}
