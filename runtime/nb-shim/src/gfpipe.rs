//! `/dev/goldfish_pipe` (also `/dev/qemu_pipe`, `/dev/android_pipe`): the
//! emulator's channel between guest programs and host services (card G1; so far only the connection, no services).
//!
//! Opening the device connects a stream socket to the supervisor's `pipe`
//! socket. As on the emulator, the guest's first write names the service
//! (`pipe:<name>\0`); what happens then is the supervisor's business
//! (`nb_supervisor::gfpipe`). The descriptor needs no further emulation.
//!
//! From Android 12 on, the guest's programs first try the same services over
//! `AF_VSOCK`, port 5000 of the host (`net::vsock_socket`), and the
//! clipboard and the radio have no other way.

use crate::sys;
use crate::sys::*;
use nb_abi::errno::*;
use nb_abi::nr;

const AF_UNIX: usize = 1;
const SOCK_STREAM: usize = 1;
const SOL_SOCKET: usize = 1;
const SO_SNDBUF: usize = 7;
const O_NONBLOCK: u32 = 0o4000;

/// File name of the supervisor's socket in the container's `run` directory.
pub const SOCK_NAME: &[u8] = b"pipe";

/// The guest paths that name the device.
pub fn is_device(guest: &[u8]) -> bool {
    matches!(
        guest,
        b"/dev/goldfish_pipe"
            // Android 14's name.
            | b"/dev/goldfish_pipe_dprctd"
            | b"/dev/qemu_pipe"
            | b"/dev/android_pipe"
    )
}

#[repr(C)]
struct SockaddrUn {
    family: u16,
    path: [u8; 108],
}

/// `open` of the device. Without a supervisor (a command run outside a
/// booted guest) the device does not exist.
///
/// `O_NONBLOCK` is ignored. Only `qemu_pipe_open` of Android 11 and later
/// asks for it (graphics; what polls sets it with `fcntl`), and it answers
/// `EAGAIN` by trying again at once: a guest thread that waited for the
/// renderer kept a core busy, at a higher priority than the renderer's
/// thread, which could then not run there.
pub fn open(flags: u32) -> isize {
    // SOCK_CLOEXEC has the value of the open flag.
    let kind = SOCK_STREAM | (flags & O_CLOEXEC) as usize;
    // SAFETY: plain syscalls on local data.
    unsafe {
        let fd = sys!(nr::SOCKET, AF_UNIX, kind, 0);
        if fd < 0 {
            return fd;
        }
        let r = connect(fd);
        if r < 0 {
            sys!(nr::CLOSE, fd);
            return r;
        }
        fd
    }
}

/// [`open`], then names the service (`pipe:<name>\0`).
pub fn open_service(flags: u32, name: &[u8]) -> isize {
    let fd = open(flags);
    if fd >= 0 {
        // SAFETY: valid buffer; a new connection has room for it.
        unsafe { sys!(nr::WRITE, fd, name.as_ptr(), name.len()) };
    }
    fd
}

/// Asks the supervisor for a descriptor: `name` is a service that answers
/// with an errno (0: none) and the descriptor (nb-supervisor's appfuse.rs).
pub fn descriptor_from(flags: u32, name: &[u8]) -> isize {
    let sock = open_service(O_CLOEXEC, name);
    if sock < 0 {
        return sock;
    }
    let (errno, fd) = crate::binder::recv_descriptor(sock as i32);
    // SAFETY: closing the socket opened above; setting flags of our own new
    // descriptor.
    unsafe {
        sys!(nr::CLOSE, sock);
        if fd < 0 {
            return -(if errno == 0 { EIO } else { errno } as isize);
        }
        if flags & O_CLOEXEC == 0 {
            const F_SETFD: usize = 2;
            sys!(nr::FCNTL64, fd, F_SETFD, 0);
        }
        if flags & O_NONBLOCK != 0 {
            const F_SETFL: usize = 4;
            sys!(nr::FCNTL64, fd, F_SETFL, O_NONBLOCK);
        }
    }
    fd as isize
}

/// Connects the unix stream socket `fd` to the supervisor's pipe service;
/// `-ENOENT` without one.
pub fn connect(fd: isize) -> isize {
    let dir = st().sock_dir.as_bytes();
    let mut addr = SockaddrUn {
        family: AF_UNIX as u16,
        path: [0; 108],
    };
    let n = dir.len() + 1 + SOCK_NAME.len();
    if n >= addr.path.len() {
        return -(ENAMETOOLONG as isize);
    }
    addr.path[..dir.len()].copy_from_slice(dir);
    addr.path[dir.len()] = b'/';
    addr.path[dir.len() + 1..n].copy_from_slice(SOCK_NAME);
    // A whole video frame fits (a 1080p one is 3 MB), so that its sender does
    // not wait for the renderer to read it in pieces. The kernel doubles the
    // value and caps it at net.core.wmem_max.
    let size = 4u32 << 20;
    // SAFETY: plain syscalls on local data.
    unsafe {
        sys!(
            nr::SETSOCKOPT,
            fd,
            SOL_SOCKET,
            SO_SNDBUF,
            &size as *const u32,
            4
        )
    };
    // SAFETY: a plain syscall on local data.
    let r = unsafe { sys!(nr::CONNECT, fd, &addr as *const SockaddrUn, 2 + n + 1) };
    if r < 0 { -(ENOENT as isize) } else { 0 }
}
