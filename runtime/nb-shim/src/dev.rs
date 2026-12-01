//! Connections to the supervisor's device socket (`run/dev`), and the
//! virtual input device `/dev/input/event0` built on one (card N2).
//!
//! The guest's descriptor for the input device is the socket itself: the
//! supervisor sends one packet of `struct input_event` per report, so
//! `read`, `poll` and `epoll` need no emulation. Only the `EVIOC*` ioctls
//! are answered here, from the constants in `nb_abi::devipc::input`.

use crate::sys;
use crate::sys::*;
use nb_abi::devipc::input::*;
use nb_abi::devipc::*;
use nb_abi::errno::*;
use nb_abi::nr;

const AF_UNIX: u16 = 1;
const SOCK_SEQPACKET: usize = 5;
const O_NONBLOCK: u32 = 0o4000;
const MSG_NOSIGNAL: usize = 0x4000;
const MSG_CMSG_CLOEXEC: usize = 0x4000_0000;
const SOL_SOCKET: i32 = 1;
const SCM_RIGHTS: i32 = 1;

#[repr(C)]
struct SockaddrUn {
    family: u16,
    path: [u8; 108],
}

fn dev_addr() -> Option<(SockaddrUn, usize)> {
    let dir = st().sock_dir.as_bytes();
    let mut addr = SockaddrUn {
        family: AF_UNIX,
        path: [0; 108],
    };
    let n = dir.len() + 1 + DEV_SOCK.len();
    if dir.is_empty() || n >= addr.path.len() {
        return None;
    }
    addr.path[..dir.len()].copy_from_slice(dir);
    addr.path[dir.len()] = b'/';
    addr.path[dir.len() + 1..n].copy_from_slice(DEV_SOCK);
    Some((addr, n))
}

/// The logger's ioctls (`_IO(0xAE, n)`) on Android 4.4's `/dev/log/*`
/// (card E4): the buffer's size, what a reader has not read yet, the next
/// entry's length, and emptying the buffer.
pub const LOGGER_IOCTLS: &[u32] = &[0xae01, 0xae02, 0xae03, 0xae04];
const SO_TYPE: usize = 3;
const FIONREAD: usize = 0x541b;
const MSG_PEEK: usize = 2;
const MSG_TRUNC: usize = 0x20;
const MSG_DONTWAIT: usize = 0x40;

/// A trapped ioctl with a logger request number.
///
/// # Safety
/// `a` holds the guest's `ioctl` arguments.
pub unsafe fn log_ioctl(a: &[usize; 6]) -> isize {
    let fd = a[0];
    let mut ty = 0i32;
    let mut len = 4u32;
    // SAFETY: valid output buffers; any descriptor may be asked.
    let is_socket = unsafe {
        sys!(
            nr::GETSOCKOPT,
            fd,
            SOL_SOCKET,
            SO_TYPE,
            &mut ty as *mut i32,
            &mut len as *mut u32
        )
    } == 0;
    if sys::st().profile & nb_abi::PROFILE_LEGACY_LOGGER == 0 || !is_socket {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(nr::IOCTL as usize, a) };
    }
    match a[1] {
        0xae01 => LOG_BUF_SIZE as isize,
        // Unread bytes: a reader's socket holds exactly those (SIOCINQ).
        0xae02 => {
            let mut n = 0i32;
            // SAFETY: valid output buffer.
            let r = unsafe { sys!(nr::IOCTL, fd, FIONREAD, &mut n as *mut i32) };
            if r < 0 { 0 } else { n as isize }
        }
        // The next entry's length, 0 if there is none.
        0xae03 => {
            // SAFETY: a zero-length peek writes nothing.
            let r = unsafe {
                sys!(
                    nr::RECVFROM,
                    fd,
                    0,
                    0,
                    MSG_PEEK | MSG_TRUNC | MSG_DONTWAIT,
                    0,
                    0
                )
            };
            r.max(0)
        }
        // Empty the buffer: through the writer's connection.
        _ => {
            // SAFETY: valid buffer.
            let r = unsafe {
                sys!(
                    nr::SENDTO,
                    fd,
                    LOG_FLUSH.as_ptr(),
                    LOG_FLUSH.len(),
                    MSG_NOSIGNAL,
                    0,
                    0
                )
            };
            if r < 0 { r } else { 0 }
        }
    }
}

/// Connects to the device socket and sends the device name. `flags` are
/// open flags; `O_CLOEXEC` and `O_NONBLOCK` carry over to the socket.
fn connect(name: &[u8], flags: u32) -> isize {
    let Some((addr, n)) = dev_addr() else {
        return -(ENOENT as isize);
    };
    // SOCK_CLOEXEC and SOCK_NONBLOCK have the values of the open flags.
    let kind = SOCK_SEQPACKET | (flags & (O_CLOEXEC | O_NONBLOCK)) as usize;
    // SAFETY: plain syscalls on local data.
    unsafe {
        let fd = sys!(nr::SOCKET, AF_UNIX as usize, kind, 0);
        if fd < 0 {
            return fd;
        }
        let mut r = sys!(nr::CONNECT, fd, &addr as *const SockaddrUn, 2 + n + 1);
        if r >= 0 {
            r = sys!(
                nr::SENDTO,
                fd,
                name.as_ptr(),
                name.len(),
                MSG_NOSIGNAL,
                0,
                0
            );
        }
        if r < 0 {
            sys!(nr::CLOSE, fd);
            // No supervisor: the device does not exist.
            return -(ENOENT as isize);
        }
        fd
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

/// `struct cmsghdr` followed by room for one descriptor.
#[repr(C)]
struct OneFd {
    len: usize,
    level: i32,
    ty: i32,
    fd: i32,
    pad: i32,
}

/// The supervisor's framebuffer memfd, or a negative errno when there is no
/// supervisor or it does not answer properly.
pub fn fetch_fb(flags: u32) -> isize {
    let sock = connect(DEV_FB, O_CLOEXEC);
    if sock < 0 {
        return sock;
    }
    let mut info = FbInfo::default();
    let iov = Iovec {
        base: &mut info as *mut FbInfo as usize,
        len: core::mem::size_of::<FbInfo>(),
    };
    let mut ctl = OneFd {
        len: 0,
        level: 0,
        ty: 0,
        fd: -1,
        pad: 0,
    };
    let mut msg = MsgHdr {
        name: 0,
        namelen: 0,
        iov: &iov as *const Iovec as usize,
        iovlen: 1,
        control: &mut ctl as *mut OneFd as usize,
        controllen: core::mem::size_of::<OneFd>(),
        flags: 0,
    };
    let cloexec = if flags & O_CLOEXEC != 0 {
        MSG_CMSG_CLOEXEC
    } else {
        0
    };
    let mut n;
    loop {
        // SAFETY: valid msghdr pointing at live buffers.
        n = unsafe { sys!(nr::RECVMSG, sock, &mut msg as *mut MsgHdr, cloexec) };
        if n != -(EINTR as isize) {
            break;
        }
    }
    // SAFETY: closing our own socket.
    unsafe { sys!(nr::CLOSE, sock) };
    let got_fd = msg.controllen >= core::mem::size_of::<usize>() + 12
        && ctl.level == SOL_SOCKET
        && ctl.ty == SCM_RIGHTS
        && ctl.fd >= 0;
    if n != core::mem::size_of::<FbInfo>() as isize || info.magic != FB_INFO_MAGIC || !got_fd {
        if got_fd {
            // SAFETY: closing a descriptor we just received.
            unsafe { sys!(nr::CLOSE, ctl.fd) };
        }
        return -(ENOENT as isize);
    }
    ctl.fd as isize
}

/// `open("/dev/log/<name>")` (card E4): a writer's descriptor is a
/// connection to the supervisor, one message per `writev`; a reader's is a
/// socket the supervisor fills with `struct logger_entry` packets.
pub fn open_log(name: &[u8], flags: u32) -> isize {
    let mut dev = [0u8; 32];
    let reading = flags & 3 == 0;
    let prefix = if reading { DEV_LOG_READ } else { DEV_LOG_WRITE };
    let n = prefix.len() + name.len();
    if n > dev.len() {
        return -(ENOENT as isize);
    }
    dev[..prefix.len()].copy_from_slice(prefix);
    dev[prefix.len()..n].copy_from_slice(name);
    if !reading {
        return connect(&dev[..n], flags);
    }
    let sock = connect(&dev[..n], O_CLOEXEC);
    if sock < 0 {
        return sock;
    }
    let mut magic = 0u32;
    let iov = Iovec {
        base: &mut magic as *mut u32 as usize,
        len: 4,
    };
    let mut ctl = OneFd {
        len: 0,
        level: 0,
        ty: 0,
        fd: -1,
        pad: 0,
    };
    let mut msg = MsgHdr {
        name: 0,
        namelen: 0,
        iov: &iov as *const Iovec as usize,
        iovlen: 1,
        control: &mut ctl as *mut OneFd as usize,
        controllen: core::mem::size_of::<OneFd>(),
        flags: 0,
    };
    let cloexec = if flags & O_CLOEXEC != 0 {
        MSG_CMSG_CLOEXEC
    } else {
        0
    };
    let mut r;
    loop {
        // SAFETY: valid msghdr pointing at live buffers.
        r = unsafe { sys!(nr::RECVMSG, sock, &mut msg as *mut MsgHdr, cloexec) };
        if r != -(EINTR as isize) {
            break;
        }
    }
    // SAFETY: closing our own socket.
    unsafe { sys!(nr::CLOSE, sock) };
    let got_fd = msg.controllen >= core::mem::size_of::<usize>() + 12
        && ctl.level == SOL_SOCKET
        && ctl.ty == SCM_RIGHTS
        && ctl.fd >= 0;
    if r != 4 || magic != LOG_READER_MAGIC || !got_fd {
        if got_fd {
            // SAFETY: closing a descriptor we just received.
            unsafe { sys!(nr::CLOSE, ctl.fd) };
        }
        return -(ENOENT as isize);
    }
    if flags & O_NONBLOCK != 0 {
        const F_GETFL: usize = 3;
        const F_SETFL: usize = 4;
        // SAFETY: plain fcntl on the descriptor we received.
        unsafe {
            let fl = sys!(nr::FCNTL64, ctl.fd, F_GETFL);
            if fl >= 0 {
                sys!(
                    nr::FCNTL64,
                    ctl.fd,
                    F_SETFL,
                    fl as usize | O_NONBLOCK as usize
                );
            }
        }
    }
    ctl.fd as isize
}

/// True for the guest path of the virtual input device.
pub fn is_input(guest: &[u8]) -> bool {
    guest == b"/dev/input/event0"
}

/// `open("/dev/input/event0")`.
pub fn open_input(flags: u32) -> isize {
    #[cfg(target_pointer_width = "64")]
    let name = DEV_INPUT64;
    #[cfg(target_pointer_width = "32")]
    let name = DEV_INPUT32;
    connect(name, flags)
}

/// `open("/dev/eac")`: the emulator's sound device, served by the
/// supervisor (docs/specs/audio.md). A small send buffer makes `write`
/// block about as long as the sound takes to play, as the device's did.
pub fn open_eac(flags: u32) -> isize {
    let fd = connect(DEV_EAC, flags);
    if fd >= 0 {
        const SOL_SOCKET: usize = 1;
        const SO_SNDBUF: usize = 7;
        let size = audio::OUT_SOCKET_BUFFER as i32;
        // SAFETY: valid option buffer.
        unsafe {
            sys!(
                nr::SETSOCKOPT,
                fd,
                SOL_SOCKET,
                SO_SNDBUF,
                &size as *const i32,
                4usize
            )
        };
    }
    fd
}

/// `open("/dev/nbpcm")`: one stream of Nestbox's audio HAL (card R6,
/// docs/specs/audio.md). The HAL sends the stream's header itself and sizes
/// the socket's buffers.
pub fn open_pcm(flags: u32) -> isize {
    connect(DEV_PCM, flags)
}

/// True if `fd` is a socket connected to the supervisor's device socket.
fn is_dev_conn(fd: i32) -> bool {
    let Some((want, n)) = dev_addr() else {
        return false;
    };
    let mut addr = SockaddrUn {
        family: 0,
        path: [0; 108],
    };
    let mut len = core::mem::size_of::<SockaddrUn>() as u32;
    // SAFETY: valid output buffers.
    let r = unsafe {
        sys!(
            nr::GETPEERNAME,
            fd,
            &mut addr as *mut SockaddrUn,
            &mut len as *mut u32
        )
    };
    r == 0 && addr.family == AF_UNIX && addr.path[..n] == want.path[..n] && addr.path[n] == 0
}

const fn set_bit(bits: &mut [u8], bit: u16) {
    let i = (bit / 8) as usize;
    if i < bits.len() {
        bits[i] |= 1 << (bit % 8);
    }
}

/// Copies `src`, zero-padded or cut to `size` bytes, to the guest.
///
/// # Safety
/// `dst` must be writable for `size` bytes.
unsafe fn put(dst: usize, size: usize, src: &[u8]) -> isize {
    let n = src.len().min(size);
    // SAFETY: per the contract.
    unsafe {
        core::ptr::write_bytes(dst as *mut u8, 0, size);
        core::ptr::copy_nonoverlapping(src.as_ptr(), dst as *mut u8, n);
    }
    size as isize
}

/// A trapped ioctl of type `'E'` (evdev).
///
/// # Safety
/// `a` holds the guest's `ioctl` arguments.
pub unsafe fn ioctl(a: &[usize; 6]) -> isize {
    let fd = a[0] as i32;
    if fd < 0 || !is_dev_conn(fd) {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(nr::IOCTL as usize, a) };
    }
    let req = a[1] as u32;
    let (dir, size, num) = (req >> 30, ((req >> 16) & 0x3fff) as usize, req & 0xff);
    let arg = a[2];
    // Writes from the guest (grab, clock id, LEDs, force feedback).
    if dir & 2 == 0 {
        return match num {
            // EVIOCGRAB, EVIOCREVOKE, EVIOCSCLOCKID: the clock is always
            // CLOCK_MONOTONIC, which is what the guest asks for.
            0x90 | 0x91 | 0xa0 => 0,
            _ => -(EINVAL as isize),
        };
    }
    if arg == 0 {
        return -(EFAULT as isize);
    }
    let mut bits = [0u8; 96];
    // SAFETY (all arms): the request encodes that the guest's buffer holds
    // `size` bytes.
    unsafe {
        match num {
            // EVIOCGVERSION
            0x01 => put(arg, size, &0x0001_0001u32.to_le_bytes()).min(0),
            // EVIOCGID: bus (BUS_VIRTUAL), vendor, product, version.
            0x02 => put(arg, size, &[0x06, 0, 0x42, 0x4e, 1, 0, 1, 0]).min(0),
            // EVIOCGNAME: returns the length including the NUL.
            0x06 => {
                let mut name = [0u8; 32];
                name[..NAME.len()].copy_from_slice(NAME);
                put(arg, size, &name[..NAME.len() + 1]);
                (NAME.len() + 1).min(size) as isize
            }
            // EVIOCGPHYS, EVIOCGUNIQ: the device has neither.
            0x07 | 0x08 => -(ENOENT as isize),
            // EVIOCGPROP: INPUT_PROP_DIRECT, a touch screen.
            0x09 => put(arg, size, &[0x02]),
            // EVIOCGKEY, EVIOCGLED, EVIOCGSND, EVIOCGSW: nothing is down.
            0x18..=0x1b => put(arg, size, &[]),
            // EVIOCGBIT(type)
            0x20..=0x3f => {
                match (num - 0x20) as u16 {
                    0 => {
                        set_bit(&mut bits, EV_SYN);
                        set_bit(&mut bits, EV_KEY);
                        set_bit(&mut bits, EV_ABS);
                    }
                    EV_KEY => {
                        for &k in KEYS {
                            set_bit(&mut bits, k);
                        }
                        for &(first, last) in KEYBOARD {
                            for k in first..=last {
                                set_bit(&mut bits, k);
                            }
                        }
                    }
                    EV_ABS => {
                        for &axis in AXES {
                            set_bit(&mut bits, axis);
                        }
                    }
                    _ => {}
                }
                put(arg, size, &bits)
            }
            // EVIOCGABS(axis): value, minimum, maximum, fuzz, flat, resolution.
            0x40..=0x7f => {
                let axis = (num - 0x40) as u16;
                let mut info = [0u8; 24];
                // Positions span the container's screen (card K8).
                if let Some(max) = axis_max(axis, &crate::sys::st().display.or_default()) {
                    info[8..12].copy_from_slice(&max.to_le_bytes());
                }
                put(arg, size, &info).min(0)
            }
            _ => -(EINVAL as isize),
        }
    }
}
