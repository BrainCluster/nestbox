//! Unix-domain socket address translation. Spec: paths.md section 8.
//!
//! Outgoing addresses (`bind`, `connect`, `sendto`) are rewritten, and so
//! are the ones `getsockname` and `getpeername` report. Addresses reported
//! by `accept` and `recvfrom` still show host paths; see syscalls.md
//! section 12.

use crate::fs::{GuestPath, HostPath, R, xlate};
use crate::sys;
use crate::sys::*;
use nb_abi::errno::*;
use nb_abi::nr;

const AF_UNIX: u16 = 1;
const SUN_PATH: usize = 108;
const O_PATH: u32 = 0o10000000;

/// `struct sockaddr_un`.
#[repr(C)]
struct SockaddrUn {
    family: u16,
    path: [u8; SUN_PATH],
}

/// A rewritten address plus the directory fd that must stay open while it is used.
struct Rewritten {
    addr: SockaddrUn,
    len: usize,
    dirfd: isize,
    /// The supervisor's netd socket ([connect_netd]).
    netd: bool,
}

impl Rewritten {
    fn close(&self) {
        if self.dirfd >= 0 {
            // SAFETY: closing an fd this module opened.
            unsafe { sys!(nr::CLOSE, self.dirfd) };
        }
    }
}

/// The guest's own abstract socket namespace: every abstract name it uses
/// gets this prefix, with the pid of the boot's init, so guest processes
/// find each other's sockets and never the phone's (whose `adbd` listens on
/// `@jdwp-control`, which ART connects to). Card E9.
fn abstract_prefix(out: &mut [u8; 24]) -> usize {
    let mut d = [0u8; 20];
    let digits = fmt_dec(st().init_pid.max(0) as u64, &mut d);
    out[..2].copy_from_slice(b"nb");
    out[2..2 + digits.len()].copy_from_slice(digits);
    out[2 + digits.len()] = b':';
    3 + digits.len()
}

/// An abstract address (a NUL, then a name of `len - 3` bytes) in the
/// guest's namespace.
///
/// # Safety
/// `addr` must be readable for `len` bytes, `len >= 3`.
unsafe fn rewrite_abstract(addr: *const u8, len: usize) -> Result<Rewritten, isize> {
    let mut pre = [0u8; 24];
    let np = abstract_prefix(&mut pre);
    // SAFETY: caller contract.
    let name = unsafe { core::slice::from_raw_parts(addr.add(3), len - 3) };
    if name == b"xtables" {
        // iptables' lock. In the phone's namespace the guest's iptables
        // cannot take it and gives up at once, as the guest's netd expects;
        // in its own, one got further, hung holding it, and every later
        // iptables, netd included, waited forever.
        return Err(1);
    }
    if 1 + np + name.len() > SUN_PATH {
        return Err(-(ENAMETOOLONG as isize));
    }
    let mut out = Rewritten {
        addr: SockaddrUn {
            family: AF_UNIX,
            path: [0; SUN_PATH],
        },
        len: 2 + 1 + np + name.len(),
        dirfd: -1,
        netd: false,
    };
    out.addr.path[1..1 + np].copy_from_slice(&pre[..np]);
    out.addr.path[1 + np..1 + np + name.len()].copy_from_slice(name);
    Ok(out)
}

/// Translates a pathname `AF_UNIX` address, and an abstract one into the
/// guest's namespace. Returns `None` when the address is neither (other
/// family, or unnamed) and must pass unchanged.
///
/// # Safety
/// `addr` must be readable for `len` bytes.
unsafe fn rewrite(addr: *const u8, len: usize) -> Result<Option<Rewritten>, isize> {
    if addr.is_null() || len < 3 || len > core::mem::size_of::<SockaddrUn>() {
        return Ok(None);
    }
    // SAFETY: at least 3 readable bytes.
    let family = unsafe { addr.cast::<u16>().read_unaligned() };
    if family != AF_UNIX {
        return Ok(None);
    }
    // SAFETY: as above.
    if unsafe { *addr.add(2) } == 0 {
        // SAFETY: at least 3 readable bytes.
        return match unsafe { rewrite_abstract(addr, len) } {
            Ok(rw) => Ok(Some(rw)),
            // Unchanged (`rewrite_abstract`'s exceptions).
            Err(1) => Ok(None),
            Err(e) => Err(e),
        };
    }
    // The guest path is not necessarily NUL-terminated inside `len`.
    let mut guest = [0u8; SUN_PATH + 1];
    // SAFETY: len was bounded above.
    let raw = unsafe { core::slice::from_raw_parts(addr.add(2), len - 2) };
    let n = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    guest[..n].copy_from_slice(&raw[..n]);

    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: guest is a NUL-terminated local buffer.
    unsafe { xlate(AT_FDCWD, guest.as_ptr(), &mut hp, &mut g)? };
    let host = hp.bytes();

    let mut out = Rewritten {
        addr: SockaddrUn {
            family: AF_UNIX,
            path: [0; SUN_PATH],
        },
        len: 0,
        dirfd: -1,
        netd: false,
    };
    if host.len() < SUN_PATH {
        out.addr.path[..host.len()].copy_from_slice(host);
        out.len = 2 + host.len() + 1;
        return Ok(Some(out));
    }

    // Too long for sun_path: address the socket through its directory's fd.
    let slash = host.iter().rposition(|&b| b == b'/').unwrap_or(0);
    let (dir, base) = (&host[..slash.max(1)], &host[slash + 1..]);
    let mut dirz = [0u8; nb_abi::PATH_MAX + 264];
    dirz[..dir.len()].copy_from_slice(dir);
    // SAFETY: dirz is NUL-terminated.
    let dfd = unsafe {
        sys!(
            nr::OPENAT,
            AT_FDCWD,
            dirz.as_ptr(),
            O_PATH | O_DIRECTORY | O_CLOEXEC
        )
    };
    if dfd < 0 {
        return Err(dfd);
    }
    let mut d = [0u8; 20];
    let digits = fmt_dec(dfd as u64, &mut d);
    let prefix = b"/proc/self/fd/";
    let total = prefix.len() + digits.len() + 1 + base.len();
    if total >= SUN_PATH {
        // SAFETY: closing the fd opened above.
        unsafe { sys!(nr::CLOSE, dfd) };
        return Err(-(ENAMETOOLONG as isize));
    }
    let p = &mut out.addr.path;
    p[..prefix.len()].copy_from_slice(prefix);
    let mut o = prefix.len();
    p[o..o + digits.len()].copy_from_slice(digits);
    o += digits.len();
    p[o] = b'/';
    p[o + 1..o + 1 + base.len()].copy_from_slice(base);
    out.len = 2 + total + 1;
    out.dirfd = dfd;
    Ok(Some(out))
}

/// Guest sockets whose clients the supervisor serves instead of the guest's
/// own daemon (syscalls.md section 17): a `connect` to one of these paths
/// goes to the socket of the same name in the container's `run` directory.
/// `bind`, `unlink` and the rest still act on the guest path, so the guest
/// daemon that owns it (netd) keeps working undisturbed, without clients.
const SERVED: &[&[u8]] = &[
    b"/dev/socket/dnsproxyd",
    b"/dev/socket/fwmarkd",
    b"/dev/socket/netd",
];

const VOLD: &[u8] = b"/dev/socket/vold";

/// How long a `connect` waits for the supervisor's netd socket, which
/// appears once the guest's own netd is ready: tries, 20 ms apart. Android's
/// system server comes early when the phone is fast, and after a refusal it
/// sleeps five seconds, on a thread the whole boot waits for.
const NETD_TRIES: u32 = 250;

/// `connect` to the supervisor's netd socket, waiting until it exists.
///
/// # Safety
/// `a` holds the arguments of a `connect` with a valid address.
unsafe fn connect_netd(a: &[usize; 6]) -> isize {
    let mut tries = NETD_TRIES;
    loop {
        // SAFETY: forwarded.
        let r = unsafe { raw(nr::CONNECT as usize, a) };
        if (r != -(ENOENT as isize) && r != -(ECONNREFUSED as isize)) || tries == 0 {
            return r;
        }
        tries -= 1;
        let pause = [0isize, 20_000_000]; // struct timespec
        // SAFETY: a valid timespec; no remainder asked for.
        unsafe { sys!(nr::NANOSLEEP, pause.as_ptr(), 0usize) };
    }
}

/// For a `connect` to a served socket: the supervisor's address.
///
/// # Safety
/// `addr` must be readable for `len` bytes.
unsafe fn served(addr: *const u8, len: usize) -> Option<Rewritten> {
    // SAFETY: as the caller promises.
    let path = unsafe { socket_path(addr, len)? };
    // Android 5's vold too, with PROFILE_VOLD_STUB
    // (nb_supervisor::voldproto).
    let vold = st().profile & nb_abi::PROFILE_VOLD_STUB != 0 && path == VOLD;
    let name = if vold {
        &VOLD
    } else {
        SERVED.iter().find(|&&p| p == path)?
    };
    let name = &name[b"/dev/socket/".len()..];
    let dir = st().sock_dir.as_bytes();
    let n = dir.len() + 1 + name.len();
    if dir.is_empty() || n >= SUN_PATH {
        return None;
    }
    let mut out = Rewritten {
        addr: SockaddrUn {
            family: AF_UNIX,
            path: [0; SUN_PATH],
        },
        len: 2 + n + 1,
        dirfd: -1,
        netd: name == b"netd",
    };
    out.addr.path[..dir.len()].copy_from_slice(dir);
    out.addr.path[dir.len()] = b'/';
    out.addr.path[dir.len() + 1..n].copy_from_slice(name);
    Some(out)
}

/// `bind` / `connect` (address at `a[1]`, length at `a[2]`) and `sendto`
/// (address at `a[4]`, length at `a[5]`).
///
/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn with_addr(n: u32, a: &[usize; 6], idx: usize) -> R {
    // A bad address is the kernel's to refuse (card H4); the kernel takes at
    // most 128 bytes of one.
    let (addr, len) = (a[idx] as *const u8, a[idx + 1]);
    if !addr.is_null() && !readable(addr, len.min(128)) {
        return Err(-(EFAULT as isize));
    }
    // SAFETY: as below.
    let to_supervisor = if n == nr::CONNECT {
        unsafe { served(a[idx] as *const u8, a[idx + 1]) }
    } else {
        None
    };
    let rewritten = match to_supervisor {
        Some(rw) => Some(rw),
        // SAFETY: forwarded.
        None => unsafe { rewrite(a[idx] as *const u8, a[idx + 1])? },
    };
    match rewritten {
        None => Ok(unsafe { raw(n as usize, a) }),
        Some(rw) => {
            let mut b = *a;
            b[idx] = &rw.addr as *const SockaddrUn as usize;
            b[idx + 1] = rw.len;
            let netd = n == nr::CONNECT && rw.netd;
            // SAFETY: the rewritten address outlives the call.
            let r = unsafe {
                if netd {
                    connect_netd(&b)
                } else {
                    raw(n as usize, &b)
                }
            };
            rw.close();
            Ok(r)
        }
    }
}

/// `getsockname` / `getpeername`: a pathname address inside the container
/// is reported as the guest path. (Zygote compares its socket's name with
/// `/dev/socket/zygote` before every fork.)
///
/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn sockname(n: u32, a: &[usize; 6]) -> isize {
    let (addr, lenp) = (a[1] as *mut u8, a[2] as *mut u32);
    if addr.is_null() || lenp.is_null() || !readable(lenp as *const u8, 4) {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(n as usize, a) };
    }
    // SAFETY: the guest passed a readable length.
    let cap = unsafe { lenp.read_unaligned() } as usize;
    // SAFETY: the guest's own call, unchanged.
    let r = unsafe { raw(n as usize, a) };
    // SAFETY: the kernel wrote the full length of the address.
    let full = unsafe { lenp.read_unaligned() } as usize;
    if r != 0 || full < 4 || full > cap || full > core::mem::size_of::<SockaddrUn>() {
        return r;
    }
    // SAFETY: the kernel filled `full` bytes at addr.
    let bytes = unsafe { core::slice::from_raw_parts(addr, full) };
    if u16::from_ne_bytes([bytes[0], bytes[1]]) != AF_UNIX {
        return r;
    }
    if bytes[2] == 0 {
        // An abstract name: without the guest namespace's prefix.
        let mut pre = [0u8; 24];
        let np = abstract_prefix(&mut pre);
        if bytes[3..].starts_with(&pre[..np]) {
            let rest = full - 3 - np;
            // SAFETY: moving bytes within the address the kernel wrote.
            unsafe {
                core::ptr::copy(addr.add(3 + np), addr.add(3), rest);
                lenp.write_unaligned((3 + rest) as u32);
            }
        }
        return r;
    }
    if bytes[2] != b'/' {
        return r;
    }
    let host = &bytes[2..];
    let host = &host[..host.iter().position(|&b| b == 0).unwrap_or(host.len())];
    let mut out = [0u8; nb_abi::PATH_MAX + 1];
    let Ok(len) = crate::path::to_guest(st(), host, &mut out) else {
        return r;
    };
    if len < host.len() {
        // SAFETY: the guest path is shorter than what the kernel wrote.
        unsafe {
            core::ptr::copy_nonoverlapping(out.as_ptr(), addr.add(2), len);
            *addr.add(2 + len) = 0;
            lenp.write_unaligned((2 + len + 1) as u32);
        }
    }
    r
}

const AF_NETLINK: u16 = 16;
const AF_PACKET: u16 = 17;
const AF_KEY: u16 = 15;
const AF_VSOCK: u16 = 40;
const SOCK_DGRAM: usize = 2;
const SOL_SOCKET: usize = 1;
const SO_DOMAIN: usize = 39;
const NETLINK_ROUTE: usize = 0;
const SOCK_SEQPACKET: usize = 5;
const NETLINK_SELINUX: usize = 7;
const NETLINK_AUDIT: usize = 9;
const NETLINK_KOBJECT_UEVENT: usize = 15;

/// The emulator's pipe services over vsock (gfpipe.rs): the host's context
/// and port.
const VMADDR_CID_HOST: u32 = 2;
const PIPE_PORT: u32 = 5000;

/// `struct sockaddr_vm` up to the context.
const SOCKADDR_VM_MIN: usize = 12;

/// `bind` or `connect` of an `AF_VSOCK` address; `None` if it is not one.
/// The guest's vsock sockets are unix sockets (`socket_netlink`); the only
/// peer is the emulator's pipe service. A phone refuses an app vsock, and
/// where it does not, the peer would be the phone's own.
///
/// # Safety
/// None for `a`: the address is checked before it is read.
pub unsafe fn vsock_addr(connect: bool, a: &[usize; 6]) -> Option<isize> {
    let addr = a[1] as *const u8;
    if st().profile & nb_abi::PROFILE_GOLDFISH == 0
        || a[2] < 2
        || addr.is_null()
        || !readable(addr, 2)
        // SAFETY: 2 readable bytes.
        || unsafe { addr.cast::<u16>().read_unaligned() } != AF_VSOCK
    {
        return None;
    }
    if !connect {
        return Some(-(EADDRNOTAVAIL as isize));
    }
    if a[2] < SOCKADDR_VM_MIN || !readable(addr, SOCKADDR_VM_MIN) {
        return Some(-(EINVAL as isize));
    }
    // SAFETY: 12 readable bytes: family, reserved, port, context.
    let (port, cid) = unsafe {
        (
            addr.add(4).cast::<u32>().read_unaligned(),
            addr.add(8).cast::<u32>().read_unaligned(),
        )
    };
    if (cid, port) == (VMADDR_CID_HOST, PIPE_PORT) && crate::gfpipe::connect(a[0] as isize) == 0 {
        Some(0)
    } else {
        // What vsock says of a port nobody listens on.
        Some(-(ECONNRESET as isize))
    }
}

/// `socket(AF_NETLINK, ...)`. Kernel-event protocols an app may not open are
/// replaced by an unconnected unix datagram socket, which never becomes
/// readable (SP2 section 6). Other protocols pass through.
///
/// # Safety
/// None; kept `unsafe` for uniformity with the other handlers.
pub unsafe fn socket_netlink(a: &[usize; 6]) -> isize {
    // SAFETY: plain syscalls.
    unsafe {
        if a[0] as u16 == AF_KEY {
            // PF_KEY sockets need CAP_NET_ADMIN. Android 13's traffic
            // controller opens and closes one only to make the kernel wait
            // for BPF readers (synchronize_rcu) after switching its stats
            // map, and fails the switch when it cannot (card E11). Nothing
            // here reads those maps, so a stand-in will do.
            let r = raw(nr::SOCKET as usize, a);
            return if r == -(EACCES as isize) || r == -(EPERM as isize) {
                sys!(nr::SOCKET, AF_UNIX, SOCK_DGRAM | (a[1] & !0xf), 0)
            } else {
                r
            };
        }
        if a[0] as u16 == AF_VSOCK {
            return if st().profile & nb_abi::PROFILE_GOLDFISH != 0 {
                sys!(nr::SOCKET, AF_UNIX, a[1], 0)
            } else {
                raw(nr::SOCKET as usize, a)
            };
        }
        if a[0] as u16 == AF_PACKET {
            // Packet sockets need CAP_NET_RAW. The guest's interfaces are
            // Nestbox's, with no link-layer traffic to see, so a socket
            // that never becomes readable is what root would see. The
            // emulator's RIL (Android 11) opens one to watch the radio
            // interface for router advertisements and dereferences a null
            // monitor when it fails (card E11).
            let r = raw(nr::SOCKET as usize, a);
            return if r == -(EACCES as isize) || r == -(EPERM as isize) {
                sys!(nr::SOCKET, AF_UNIX, SOCK_DGRAM | (a[1] & !0xf), 0)
            } else {
                r
            };
        }
        match a[2] {
            // Route netlink: the supervisor's (rtnl): the phone refuses
            // an app the dumps that list interfaces and addresses.
            NETLINK_ROUTE => {
                let fd = route_socket(a[1] & !0xf);
                if fd >= 0 {
                    fd
                } else {
                    raw(nr::SOCKET as usize, a)
                }
            }
            NETLINK_KOBJECT_UEVENT | NETLINK_SELINUX | NETLINK_AUDIT => {
                // Keep the guest's SOCK_CLOEXEC / SOCK_NONBLOCK flags.
                sys!(nr::SOCKET, AF_UNIX, SOCK_DGRAM | (a[1] & !0xf), 0)
            }
            _ => {
                // Protocols the app may not open at all (netfilter, nflog,
                // ...) get the same stand-in.
                let r = raw(nr::SOCKET as usize, a);
                if r == -(EACCES as isize)
                    || r == -(EPERM as isize)
                    || r == -(EPROTONOSUPPORT as isize)
                {
                    sys!(nr::SOCKET, AF_UNIX, SOCK_DGRAM | (a[1] & !0xf), 0)
                } else {
                    r
                }
            }
        }
    }
}

/// A packet socket connected to the supervisor's route netlink service
/// (network.md section 10), with the guest's `SOCK_CLOEXEC` and
/// `SOCK_NONBLOCK`; negative without a supervisor. Packets keep netlink's
/// message boundaries, and a packet socket ignores the netlink address a
/// guest's `sendto` or `sendmsg` names.
fn route_socket(flags: usize) -> isize {
    let dir = st().sock_dir.as_bytes();
    let name = nb_abi::netif::RTNL_SOCK;
    let mut addr = SockaddrUn {
        family: AF_UNIX,
        path: [0; 108],
    };
    let n = dir.len() + 1 + name.len();
    if dir.is_empty() || n >= addr.path.len() {
        return -(ENAMETOOLONG as isize);
    }
    addr.path[..dir.len()].copy_from_slice(dir);
    addr.path[dir.len()] = b'/';
    addr.path[dir.len() + 1..n].copy_from_slice(name);
    // SAFETY: plain syscalls on local data.
    unsafe {
        let fd = sys!(nr::SOCKET, AF_UNIX, SOCK_SEQPACKET | flags, 0);
        if fd < 0 {
            return fd;
        }
        let r = sys!(nr::CONNECT, fd, &addr as *const SockaddrUn, 2 + n + 1);
        if r < 0 {
            sys!(nr::CLOSE, fd);
            return r;
        }
        fd
    }
}

/// `bind` with a netlink address on a real netlink socket. An app may open
/// a route socket but not bind it; the guest's `netd` treats that as fatal.
/// Report success. The socket still works for requests; no multicast events
/// arrive on it.
///
/// The socket must end up with an address all the same: `ip` compares the
/// port id of each reply with what `getsockname` reported after `bind`, and
/// waits forever if they differ. Connecting to the kernel (port 0) makes
/// the kernel assign one, exactly as a bind with port 0 would.
///
/// # Safety
/// `a` holds the guest's `bind` arguments.
pub unsafe fn bind(a: &[usize; 6]) -> R {
    // SAFETY: forwarded.
    let r = unsafe { with_addr(nr::BIND, a, 1)? };
    let addr = a[1] as *const u8;
    if (r == -(EACCES as isize) || r == -(EPERM as isize))
        && !addr.is_null()
        && a[2] >= 2
        // SAFETY: at least 2 readable bytes.
        && unsafe { addr.cast::<u16>().read_unaligned() } == AF_NETLINK
    {
        let kernel = [AF_NETLINK as u32, 0, 0];
        // SAFETY: valid 12-byte struct sockaddr_nl.
        unsafe { sys!(nr::CONNECT, a[0], kernel.as_ptr(), 12usize) };
        return Ok(0);
    }
    // SAFETY: the kernel has just read the address, `a[2]` bytes long.
    if r == 0 && unsafe { socket_path(addr, a[2]) } == Some(MDNS) {
        // SAFETY: a system call on the guest's descriptor.
        unsafe { sys!(nr::LISTEN, a[0], 4usize) };
    }
    Ok(r)
}

/// netd's network discovery socket. init creates it, netd listens on it at
/// the end of its own start; a system server that connects before that is
/// refused and sleeps five seconds while the boot waits. So it listens from
/// the start ([bind]), and an early client is accepted when netd is ready.
const MDNS: &[u8] = b"/dev/socket/mdns";

/// The path in a unix socket address.
///
/// # Safety
/// `addr` must be null or readable for `len` bytes.
unsafe fn socket_path<'a>(addr: *const u8, len: usize) -> Option<&'a [u8]> {
    if addr.is_null() || len < 3 || len > core::mem::size_of::<SockaddrUn>() {
        return None;
    }
    // SAFETY: at least 3 readable bytes, and `len` bounded above.
    let raw = unsafe { core::slice::from_raw_parts(addr, len) };
    if u16::from_ne_bytes([raw[0], raw[1]]) != AF_UNIX {
        return None;
    }
    let path = &raw[2..];
    Some(&path[..path.iter().position(|&b| b == 0).unwrap_or(path.len())])
}

/// True if the guest is binding (or connecting to) a netlink or packet
/// address on one of our stand-in sockets; that is reported as successful.
///
/// # Safety
/// `addr` must be readable for `len` bytes.
pub unsafe fn is_fake_netlink_bind(fd: i32, addr: *const u8, len: usize) -> bool {
    if addr.is_null() || len < 2 || !readable(addr, 2) {
        return false;
    }
    // SAFETY: at least 2 readable bytes; getsockopt writes to local variables.
    unsafe {
        let family = addr.cast::<u16>().read_unaligned();
        if family != AF_NETLINK && family != AF_PACKET {
            return false;
        }
        let mut domain = 0i32;
        let mut size = 4u32;
        let r = sys!(
            nr::GETSOCKOPT,
            fd,
            SOL_SOCKET,
            SO_DOMAIN,
            &mut domain as *mut i32,
            &mut size as *mut u32
        );
        r == 0 && domain == AF_UNIX as i32
    }
}

/// `sendto` with an address (trapped only then; a unix socket path is
/// translated, `with_addr`). A netfilter log configuration message to the
/// kernel from one of our stand-in netlink sockets counts as sent and goes
/// nowhere: Android 9's `netd` configures netfilter logging this way and
/// exits when the send fails. Everything else passes through.
///
/// # Safety
/// `a` holds the guest's `sendto` arguments.
pub unsafe fn sendto(a: &[usize; 6]) -> isize {
    // SAFETY: the address is the guest's, `a[5]` bytes long.
    if unsafe { is_fake_netlink_bind(a[0] as i32, a[4] as *const u8, a[5]) }
        // SAFETY: the guest's buffer, `a[2]` bytes long.
        && unsafe { is_nflog_config(a[1] as *const u8, a[2]) }
    {
        return a[2] as isize;
    }
    // SAFETY: forwarded; a unix socket path is translated.
    match unsafe { with_addr(nr::SENDTO, a, 4) } {
        Ok(r) | Err(r) => r,
    }
}

/// A netfilter log configuration request (nfnetlink, `NFNL_SUBSYS_ULOG`
/// `NFULNL_MSG_CONFIG`) that asks for no acknowledgement. Other requests to
/// the kernel on a stand-in socket still fail: their senders may wait for
/// an answer that would never come (Android 7.1's netd did).
///
/// # Safety
/// `buf` must be readable for `len` bytes.
unsafe fn is_nflog_config(buf: *const u8, len: usize) -> bool {
    const NFULNL_CONFIG: u16 = 4 << 8 | 1;
    const NLM_F_ACK: u16 = 4;
    if buf.is_null() || len < 16 {
        return false;
    }
    // SAFETY: at least 16 readable bytes: struct nlmsghdr.
    let (ty, flags) = unsafe {
        (
            buf.add(4).cast::<u16>().read_unaligned(),
            buf.add(6).cast::<u16>().read_unaligned(),
        )
    };
    ty == NFULNL_CONFIG && flags & NLM_F_ACK == 0
}

const SO_PEERCRED: usize = 17;

/// Reads the virtual credentials of another guest process straight from its
/// state area, which sits at a fixed address in every guest process (SP1).
pub(crate) fn peer_creds(pid: i32) -> Option<nb_abi::Creds> {
    peer_read(pid, core::mem::offset_of!(nb_abi::ProcState, creds))
}

/// Reads a field of another guest process's state, `field` bytes into it.
/// `T` is plain data: any bytes make a value.
pub(crate) fn peer_read<T: Copy>(pid: i32, field: usize) -> Option<T> {
    let mut creds = core::mem::MaybeUninit::<T>::uninit();
    let size = core::mem::size_of::<T>();
    let offset = nb_abi::STATE_OFFSET + field;
    // The peer may be a 64-bit or a 32-bit process, and a 32-bit one may run
    // under nb-a32, with its memory in the arena (card Y8; seen from a
    // 32-bit process, nb-a32 itself adds the arena for a translated peer).
    for base in [
        nb_abi::ZONE_BASE_ARM64,
        nb_abi::A32_ARENA + nb_abi::ZONE_BASE_ARM,
        nb_abi::ZONE_BASE_ARM,
    ] {
        let Ok(remote_addr) = usize::try_from(base) else {
            continue;
        };
        let local = [creds.as_mut_ptr() as usize, size];
        let remote = [remote_addr + offset, size];
        // SAFETY: valid iovecs; the kernel validates the remote range.
        let n = unsafe {
            sys!(
                nr::PROCESS_VM_READV,
                pid,
                local.as_ptr(),
                1,
                remote.as_ptr(),
                1,
                0
            )
        };
        if n == size as isize {
            // SAFETY: fully initialised by the kernel; T is plain data.
            return Some(unsafe { creds.assume_init() });
        }
    }
    // A 32-bit process cannot name a 64-bit peer's zone (above 4 GiB) in
    // process_vm_readv: read it through /proc/<pid>/mem, whose pread64
    // takes a 64-bit offset (card E5: the 32-bit zygote saw system_server
    // as the host app and refused to start every 32-bit app).
    #[cfg(target_arch = "arm")]
    if let Some(c) = peer_read_mem(pid, nb_abi::ZONE_BASE_ARM64 + offset as u64) {
        return Some(c);
    }
    None
}

/// `peer_read` for a 64-bit peer seen from a 32-bit process.
#[cfg(target_arch = "arm")]
fn peer_read_mem<T: Copy>(pid: i32, addr: u64) -> Option<T> {
    if pid <= 0 {
        return None;
    }
    let mut num = [0u8; 20];
    let digits = sys::fmt_dec(pid as u64, &mut num);
    let mut name = [0u8; 32];
    let mut n = 0;
    for part in [b"/proc/" as &[u8], digits, b"/mem\0"] {
        name[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    let mut creds = core::mem::MaybeUninit::<T>::uninit();
    let size = core::mem::size_of::<T>();
    // SAFETY: valid path and buffer; arm EABI passes the 64-bit offset in an
    // even register pair, after a padding argument.
    let r = unsafe {
        let fd = sys!(nr::OPENAT, AT_FDCWD, name.as_ptr(), O_RDONLY | O_CLOEXEC);
        if is_err(fd) {
            return None;
        }
        let r = sys!(
            nr::PREAD64,
            fd,
            creds.as_mut_ptr(),
            size,
            0,
            addr as u32,
            (addr >> 32) as u32
        );
        sys!(nr::CLOSE, fd);
        r
    };
    if r == size as isize {
        // SAFETY: fully read; T is plain data.
        return Some(unsafe { creds.assume_init() });
    }
    None
}

/// `getsockopt(SO_PEERCRED)`: report the peer's guest uid and gid instead of
/// the host app's, and the container's init as pid 1, as `/proc/1` shows it
/// (card E11: Android 11's init treats a `selinux.restorecon_recursive` set
/// by any pid but 1 as a request, so its own "done" answer started the
/// restorecon again, for good, and vold waited for it with user 0 locked).
///
/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn getsockopt(a: &[usize; 6]) -> isize {
    // SAFETY: forwarded unchanged.
    let r = unsafe { raw(nr::GETSOCKOPT as usize, a) };
    if r != 0 || a[1] != SOL_SOCKET || a[2] != SO_PEERCRED || a[3] == 0 {
        return r;
    }
    // struct ucred { pid_t pid; uid_t uid; gid_t gid; }
    let ucred = a[3] as *mut u32;
    // SAFETY: the kernel just filled the guest's buffer.
    unsafe {
        let pid = ucred.read_unaligned() as i32;
        if let Some(c) = peer_creds(pid) {
            ucred.add(1).write_unaligned(c.euid);
            ucred.add(2).write_unaligned(c.egid);
        }
        if pid > 1 && pid == st().init_pid {
            ucred.write_unaligned(1);
        }
    }
    r
}

// ---------------------------------------------------------------------------
// Interface ioctls (network.md section 10)
// ---------------------------------------------------------------------------

const SIOCGIFFLAGS: u32 = 0x8913;
const SIOCSIFFLAGS: u32 = 0x8914;
const SIOCGIFADDR: u32 = 0x8915;
const SIOCGIFBRDADDR: u32 = 0x8919;
const SIOCGIFNETMASK: u32 = 0x891b;
const SIOCGIFMTU: u32 = 0x8921;
const SIOCGIFHWADDR: u32 = 0x8927;
const SIOCGIFINDEX: u32 = 0x8933;

/// The interface getters the shim answers: Android 5's Java
/// `NetworkInterface` asks them for each interface, and the phone refuses
/// an app. `SIOCSIFFLAGS` on the guest's own interfaces succeeds and
/// changes nothing: they are Nestbox's, always up (the emulator's RIL on
/// Android 11 sets `eth0`'s flags and stops when it cannot, card E11).
pub const IFREQ_IOCTLS: &[u32] = &[
    SIOCGIFFLAGS,
    SIOCSIFFLAGS,
    SIOCGIFADDR,
    SIOCGIFBRDADDR,
    SIOCGIFNETMASK,
    SIOCGIFMTU,
    SIOCGIFHWADDR,
    SIOCGIFINDEX,
];

/// A `struct sockaddr_in` with `ip`, in an ifreq's union.
fn put_inet(out: *mut u8, ip: [u8; 4]) {
    let mut sa = [0u8; 16];
    sa[..2].copy_from_slice(&2u16.to_ne_bytes()); // AF_INET
    sa[4..8].copy_from_slice(&ip);
    // SAFETY: the caller's ifreq has 16 bytes of union at `out`.
    unsafe { core::ptr::copy_nonoverlapping(sa.as_ptr(), out, 16) };
}

/// `ioctl(fd, SIOCGIF*, struct ifreq *)`: answered from `nb_abi::netif` for
/// the guest's own interfaces (`lo`, `eth0`); other names go to the kernel.
///
/// # Safety
/// `a[2]` must point to a guest `struct ifreq` (16-byte name, then the
/// union).
pub unsafe fn ifreq_ioctl(a: &[usize; 6]) -> isize {
    let req = a[2] as *mut u8;
    if req.is_null() {
        return -(EFAULT as isize);
    }
    let mut name = [0u8; 16];
    // SAFETY: an ifreq starts with a 16-byte name.
    unsafe { core::ptr::copy_nonoverlapping(req, name.as_mut_ptr(), 16) };
    let len = name.iter().position(|&b| b == 0).unwrap_or(16);
    let Some(i) = nb_abi::netif::by_name(&name[..len]) else {
        // SAFETY: forwarded unchanged.
        return unsafe { raw(nr::IOCTL as usize, a) };
    };
    // SAFETY: the union follows the name.
    let u = unsafe { req.add(16) };
    // SAFETY: writes stay within the ifreq's 16-byte union.
    unsafe {
        match a[1] as u32 {
            SIOCGIFFLAGS => u.cast::<u16>().write_unaligned(i.flags as u16),
            SIOCSIFFLAGS => {}
            SIOCGIFADDR => put_inet(u, i.ipv4),
            SIOCGIFBRDADDR => put_inet(u, i.broadcast),
            SIOCGIFNETMASK => put_inet(u, nb_abi::netif::netmask(i.prefix)),
            SIOCGIFMTU => u.cast::<i32>().write_unaligned(i.mtu as i32),
            SIOCGIFINDEX => u.cast::<i32>().write_unaligned(i.index as i32),
            SIOCGIFHWADDR => {
                u.cast::<u16>().write_unaligned(i.arp_type);
                core::ptr::copy_nonoverlapping(i.hwaddr.as_ptr(), u.add(2), 6);
            }
            _ => return raw(nr::IOCTL as usize, a),
        }
    }
    0
}
