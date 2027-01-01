//! Network services for the guest (cards W1, W2; syscalls.md section 17).
//!
//! Guest sockets are host sockets: data needs no help. What the guest's
//! own `netd` would do for it, it cannot do inside an app sandbox (routing
//! rules, socket marks, its own DNS traffic per network), so the
//! supervisor serves its three client sockets instead. The shim sends a
//! guest `connect` to `/dev/socket/{dnsproxyd,fwmarkd,netd}` here.
//!
//! - `dnsproxyd`: name lookups, answered with the phone's own resolver;
//!   ad servers are not found when the virtual phone blocks them
//!   (adhosts).
//! - `fwmarkd`: asked on every guest `connect`, `accept` and network
//!   selection to mark the socket; always answers success. All guest
//!   traffic uses the phone's default network.
//! - `netd`: system_server's command channel. Every command succeeds;
//!   queries get the answers of a device with no interfaces of its own.
//!
//! Each listener has a thread, each connection one more: lookups block.

use std::ffi::{CStr, CString};
use std::io::Write as _;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::netproto::*;

pub struct Listeners {
    dnsproxyd: RawFd,
    /// Route netlink for the guest (rtnl, `nb_abi::netif::RTNL_SOCK`).
    rtnl: RawFd,
    fwmarkd: RawFd,
    /// Where the netd stub listens once the guest's own netd is ready.
    netd_path: PathBuf,
    /// The guest netd's command socket (host path).
    guest_netd: PathBuf,
    log: PathBuf,
    legacy_addrinfo: bool,
    /// netd lists eth0 (Android 4.4's Ethernet tracker, card E4).
    netd_eth0: bool,
    /// The phone's network as the app writes it (network.md section 11).
    state: PathBuf,
    /// Ad servers are not found (adhosts).
    block_ads: bool,
    /// Android 5's vold stand-in (voldproto): its listener and the host
    /// directory of the SD card.
    vold: Option<(RawFd, PathBuf)>,
}

/// The guest's `getaddrinfo` answer format ([Listeners::bind]).
static LEGACY_ADDRINFO: AtomicBool = AtomicBool::new(false);
/// netd lists eth0 (netproto::netd_answer, card E4).
static NETD_ETH0: AtomicBool = AtomicBool::new(false);
/// Android 4.4's Ethernet tracker has connected ([link_events]).
static TRACKER_UP: AtomicBool = AtomicBool::new(false);

/// True if something accepts connections at `path` (a stream socket).
fn listening(path: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(path).is_ok()
}

/// A listening, blocking unix stream socket at `path`.
fn listen_stream(path: &Path) -> Result<RawFd, String> {
    listen_kind(path, libc::SOCK_STREAM)
}

/// A listening, blocking unix socket of type `kind` at `path`.
fn listen_kind(path: &Path, kind: libc::c_int) -> Result<RawFd, String> {
    let _ = std::fs::remove_file(path);
    let cpath = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: plain syscalls with valid arguments; results are checked.
    unsafe {
        let s = libc::socket(libc::AF_UNIX, kind | libc::SOCK_CLOEXEC, 0);
        if s < 0 {
            return Err(format!("socket: {}", std::io::Error::last_os_error()));
        }
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        addr.sun_family = libc::AF_UNIX as _;
        let bytes = cpath.as_bytes_with_nul();
        if bytes.len() > addr.sun_path.len() {
            return Err(format!("socket path too long: {}", path.display()));
        }
        for (d, b) in addr.sun_path.iter_mut().zip(bytes) {
            *d = *b as _;
        }
        let len =
            (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len()) as libc::socklen_t;
        if libc::bind(s, (&addr as *const libc::sockaddr_un).cast(), len) != 0
            || libc::listen(s, 64) != 0
        {
            return Err(format!(
                "{}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        Ok(s)
    }
}

impl Listeners {
    /// Creates the sockets in `run`; called before the guest starts so that
    /// they exist when its first process looks for them.
    /// `guest_root` is the container's root directory on the host.
    ///
    /// `legacy_addrinfo`: the guest is Android 5 or older, which reads
    /// `getaddrinfo` answers in the old format (netproto::
    /// encode_addrinfo_legacy). `netd_eth0`: netd lists the guest's eth0
    /// (netproto::netd_answer). `sdcard`: serve vold's clients too, with
    /// this host directory as the SD card (voldproto). `block_ads`: ad
    /// servers are not found (adhosts).
    pub fn bind(
        run: &Path,
        log_dir: &Path,
        guest_root: &Path,
        legacy_addrinfo: bool,
        netd_eth0: bool,
        sdcard: Option<&Path>,
        block_ads: bool,
    ) -> Result<Listeners, String> {
        let netd_path = run.join("netd");
        let _ = std::fs::remove_file(&netd_path);
        let log = log_dir.join("netd.log");
        let _ = std::fs::remove_file(&log);
        Ok(Listeners {
            state: run.with_file_name("sysnet").join("eth0/nestbox"),
            dnsproxyd: listen_stream(&run.join("dnsproxyd"))?,
            rtnl: listen_kind(
                &run.join(std::ffi::OsStr::from_bytes(nb_abi::netif::RTNL_SOCK)),
                libc::SOCK_SEQPACKET,
            )?,
            fwmarkd: listen_stream(&run.join("fwmarkd"))?,
            netd_path,
            guest_netd: guest_root.join("dev/socket/netd"),
            log,
            legacy_addrinfo,
            netd_eth0,
            block_ads,
            vold: match sdcard {
                Some(dir) => Some((listen_stream(&run.join("vold"))?, dir.to_path_buf())),
                None => {
                    let _ = std::fs::remove_file(run.join("vold"));
                    None
                }
            },
        })
    }

    /// Closes the listeners (in the guest's first process after fork).
    pub fn close(&self) {
        let vold = self.vold.as_ref().map(|v| v.0);
        for fd in [self.dnsproxyd, self.fwmarkd, self.rtnl]
            .into_iter()
            .chain(vold)
        {
            // SAFETY: closing descriptors this struct owns.
            unsafe { libc::close(fd) };
        }
    }

    /// Serves all three on threads of their own, for the life of the process.
    pub fn serve(self) {
        LEGACY_ADDRINFO.store(self.legacy_addrinfo, Ordering::Relaxed);
        NETD_ETH0.store(self.netd_eth0, Ordering::Relaxed);
        BLOCK_ADS.store(self.block_ads, Ordering::Relaxed);
        let log = self.log.clone();
        let state = self.netd_eth0.then_some(self.state);
        spawn_acceptor(self.dnsproxyd, "nb-dnsproxyd", dnsproxy_conn);
        spawn_acceptor(self.fwmarkd, "nb-fwmarkd", fwmark_conn);
        spawn_acceptor(self.rtnl, "nb-rtnl", rtnl_conn);
        if let Some((fd, sdcard)) = self.vold.clone() {
            spawn_acceptor(fd, "nb-vold", move |c| vold_conn(c, &sdcard));
        }
        // The netd stub must not answer before the guest's netd has
        // registered its binder service: system_server looks that service
        // up as soon as the command socket accepts it. The real netd opens
        // its command socket last, so the stub waits for that, and a client
        // that comes earlier waits for the stub (the shim's `connect`).
        // Android 5 and older have no such service: nothing to wait for.
        let wait = !self.legacy_addrinfo;
        let (netd_path, guest_netd) = (self.netd_path, self.guest_netd);
        let _ = std::thread::Builder::new()
            .name("nb-netd-wait".into())
            .spawn(move || {
                while wait && !listening(&guest_netd) {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                match listen_stream(&netd_path) {
                    Ok(fd) => spawn_acceptor(fd, "nb-netd", move |c| {
                        if let (Some(state), Ok(events)) = (state.clone(), c.try_clone()) {
                            let _ = std::thread::Builder::new()
                                .name("nb-netd-link".into())
                                .spawn(move || link_events(events, &state));
                        }
                        netd_conn(c, &log)
                    }),
                    Err(e) => eprintln!("nb-run: netd stub: {e}"),
                }
            });
    }
}

fn spawn_acceptor<F>(listener: RawFd, name: &str, handler: F)
where
    F: Fn(OwnedFd) + Send + Sync + Clone + 'static,
{
    let name = name.to_string();
    let _ = std::thread::Builder::new()
        .name(name.clone())
        .spawn(move || {
            loop {
                // SAFETY: accepting on our own listener.
                let c = unsafe {
                    libc::accept4(
                        listener,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        libc::SOCK_CLOEXEC,
                    )
                };
                if c < 0 {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                // SAFETY: a new descriptor we own.
                let conn = unsafe { OwnedFd::from_raw_fd(c) };
                let h = handler.clone();
                let _ = std::thread::Builder::new()
                    .name(format!("{name}-conn"))
                    .spawn(move || h(conn));
            }
        });
}

fn raw(fd: &OwnedFd) -> RawFd {
    use std::os::fd::AsRawFd;
    fd.as_raw_fd()
}

fn send_all(fd: &OwnedFd, mut data: &[u8]) -> bool {
    while !data.is_empty() {
        // SAFETY: valid buffer.
        let r = unsafe {
            libc::send(
                raw(fd),
                data.as_ptr().cast(),
                data.len(),
                libc::MSG_NOSIGNAL,
            )
        };
        if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        if r <= 0 {
            return false;
        }
        data = &data[r as usize..];
    }
    true
}

/// Reads one NUL-terminated message; None at end of stream.
fn read_message(fd: &OwnedFd, pending: &mut Vec<u8>) -> Option<String> {
    loop {
        if let Some(i) = pending.iter().position(|&b| b == 0) {
            let msg = String::from_utf8_lossy(&pending[..i]).into_owned();
            pending.drain(..=i);
            return Some(msg);
        }
        let mut buf = [0u8; 4096];
        // SAFETY: valid buffer.
        let r = unsafe { libc::recv(raw(fd), buf.as_mut_ptr().cast(), buf.len(), 0) };
        if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        if r <= 0 {
            return None;
        }
        pending.extend_from_slice(&buf[..r as usize]);
    }
}

// ---------------------------------------------------------------------------
// dnsproxyd
// ---------------------------------------------------------------------------

fn arg_or_null(a: &str) -> Option<CString> {
    if a == "^" { None } else { CString::new(a).ok() }
}

fn host_getaddrinfo(
    host: Option<&CStr>,
    service: Option<&CStr>,
    hints: Option<(i32, i32, i32, i32)>,
) -> Result<Vec<Answer>, i32> {
    // SAFETY: addrinfo is plain data.
    let mut h: libc::addrinfo = unsafe { std::mem::zeroed() };
    if let Some((flags, family, socktype, protocol)) = hints {
        h.ai_flags = flags;
        h.ai_family = family;
        h.ai_socktype = socktype;
        h.ai_protocol = protocol;
    }
    let mut res: *mut libc::addrinfo = std::ptr::null_mut();
    // SAFETY: valid strings or NULL, valid hints and result pointer.
    let rv = unsafe {
        libc::getaddrinfo(
            host.map_or(std::ptr::null(), |s| s.as_ptr()),
            service.map_or(std::ptr::null(), |s| s.as_ptr()),
            if hints.is_some() {
                &h
            } else {
                std::ptr::null()
            },
            &mut res,
        )
    };
    if rv != 0 {
        return Err(rv);
    }
    let mut out = Vec::new();
    let mut p = res;
    while !p.is_null() {
        // SAFETY: a list returned by getaddrinfo, freed below.
        let ai = unsafe { &*p };
        let addr = if ai.ai_addr.is_null() {
            Vec::new()
        } else {
            // SAFETY: ai_addrlen bytes at ai_addr.
            unsafe { std::slice::from_raw_parts(ai.ai_addr.cast::<u8>(), ai.ai_addrlen as usize) }
                .to_vec()
        };
        let canonname = if ai.ai_canonname.is_null() {
            None
        } else {
            // SAFETY: a NUL-terminated string from getaddrinfo.
            Some(
                unsafe { CStr::from_ptr(ai.ai_canonname) }
                    .to_bytes_with_nul()
                    .to_vec(),
            )
        };
        out.push(Answer {
            flags: ai.ai_flags,
            family: ai.ai_family,
            socktype: ai.ai_socktype,
            protocol: ai.ai_protocol,
            addr,
            canonname,
        });
        p = ai.ai_next;
    }
    // SAFETY: the list from getaddrinfo above.
    unsafe { libc::freeaddrinfo(res) };
    Ok(out)
}

/// The raw address bytes (4 or 16) inside a sockaddr_in or sockaddr_in6.
fn ip_bytes(a: &Answer) -> Option<&[u8]> {
    match a.family {
        libc::AF_INET if a.addr.len() >= 8 => Some(&a.addr[4..8]),
        libc::AF_INET6 if a.addr.len() >= 24 => Some(&a.addr[8..24]),
        _ => None,
    }
}

/// Lookups of ad servers fail as for a name that does not exist (the
/// virtual phone's setting, adhosts).
static BLOCK_ADS: AtomicBool = AtomicBool::new(false);

/// The name a lookup asks for, if it is an ad server to refuse.
fn blocked_name(args: &[String]) -> Option<&str> {
    if !BLOCK_ADS.load(Ordering::Relaxed) {
        return None;
    }
    let name = match args.first().map(String::as_str) {
        Some("getaddrinfo") => args.get(1),
        Some("gethostbyname") => args.get(2),
        _ => None,
    }?;
    crate::adhosts::blocked(name).then_some(name.as_str())
}

fn dnsproxy_answer(args: &[String]) -> Vec<u8> {
    if blocked_name(args).is_some() {
        return failure(libc::EAI_NONAME);
    }
    match args.first().map(String::as_str) {
        // getaddrinfo <host> <service> <flags> <family> <socktype> <protocol> <netid>
        Some("getaddrinfo") if args.len() >= 7 => {
            let host = arg_or_null(&args[1]);
            let service = arg_or_null(&args[2]);
            let num = |i: usize| args[i].parse::<i32>().unwrap_or(-1);
            let flags = num(3);
            // All four are -1 when the caller passed no hints.
            let hints = if flags == -1 && num(4) == -1 && num(5) == -1 && num(6) == -1 {
                None
            } else {
                Some((flags, num(4), num(5), num(6)))
            };
            match host_getaddrinfo(host.as_deref(), service.as_deref(), hints) {
                Ok(answers) if LEGACY_ADDRINFO.load(Ordering::Relaxed) => {
                    encode_addrinfo_legacy(&answers)
                }
                Ok(answers) => encode_addrinfo(&answers),
                Err(e) => failure(e),
            }
        }
        // gethostbyname <netid> <name> <family>
        Some("gethostbyname") if args.len() >= 4 => {
            let family = args[3].parse::<i32>().unwrap_or(libc::AF_INET);
            let Some(name) = arg_or_null(&args[2]) else {
                return failure(libc::EAI_NONAME);
            };
            match host_getaddrinfo(Some(&name), None, Some((0, family, libc::SOCK_STREAM, 0))) {
                Ok(answers) => {
                    let addrs: Vec<&[u8]> = answers.iter().filter_map(ip_bytes).collect();
                    if addrs.is_empty() {
                        failure(libc::EAI_NODATA)
                    } else {
                        encode_hostent(name.as_bytes(), family, &addrs)
                    }
                }
                Err(e) => failure(e),
            }
        }
        // gethostbyaddr <address text> <length> <family> <netid>
        Some("gethostbyaddr") if args.len() >= 4 => {
            let family = args[3].parse::<i32>().unwrap_or(libc::AF_INET);
            let Ok(ip) = args[1].parse::<std::net::IpAddr>() else {
                return failure(libc::EAI_NONAME);
            };
            let name = match std::net::SocketAddr::new(ip, 0) {
                std::net::SocketAddr::V4(v4) => reverse(&v4.into()),
                std::net::SocketAddr::V6(v6) => reverse(&v6.into()),
            };
            match name {
                Some(n) => {
                    let bytes: Vec<u8> = match ip {
                        std::net::IpAddr::V4(a) => a.octets().to_vec(),
                        std::net::IpAddr::V6(a) => a.octets().to_vec(),
                    };
                    encode_hostent(&n, family, &[&bytes])
                }
                None => failure(libc::EAI_NONAME),
            }
        }
        _ => failure(libc::EAI_FAIL),
    }
}

/// Reverse lookup through getnameinfo; None if the name is not known.
fn reverse(addr: &SockAddrBytes) -> Option<Vec<u8>> {
    let mut host = [0 as libc::c_char; 1025];
    // SAFETY: valid sockaddr and output buffer.
    let rv = unsafe {
        libc::getnameinfo(
            addr.0.as_ptr().cast(),
            addr.0.len() as libc::socklen_t,
            host.as_mut_ptr(),
            host.len() as _,
            std::ptr::null_mut(),
            0,
            libc::NI_NAMEREQD,
        )
    };
    if rv != 0 {
        return None;
    }
    // SAFETY: getnameinfo wrote a NUL-terminated string.
    Some(unsafe { CStr::from_ptr(host.as_ptr()) }.to_bytes().to_vec())
}

/// A sockaddr_in or sockaddr_in6 as bytes.
struct SockAddrBytes(Vec<u8>);

impl From<std::net::SocketAddrV4> for SockAddrBytes {
    fn from(a: std::net::SocketAddrV4) -> Self {
        // SAFETY: sockaddr_in is plain data.
        let mut s: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        s.sin_family = libc::AF_INET as _;
        s.sin_addr.s_addr = u32::from_ne_bytes(a.ip().octets());
        // SAFETY: viewing a plain struct as bytes.
        SockAddrBytes(
            unsafe {
                std::slice::from_raw_parts(
                    (&s as *const libc::sockaddr_in).cast::<u8>(),
                    size_of_val(&s),
                )
            }
            .to_vec(),
        )
    }
}

impl From<std::net::SocketAddrV6> for SockAddrBytes {
    fn from(a: std::net::SocketAddrV6) -> Self {
        // SAFETY: sockaddr_in6 is plain data.
        let mut s: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
        s.sin6_family = libc::AF_INET6 as _;
        s.sin6_addr.s6_addr = a.ip().octets();
        // SAFETY: viewing a plain struct as bytes.
        SockAddrBytes(
            unsafe {
                std::slice::from_raw_parts(
                    (&s as *const libc::sockaddr_in6).cast::<u8>(),
                    size_of_val(&s),
                )
            }
            .to_vec(),
        )
    }
}

fn dnsproxy_conn(conn: OwnedFd) {
    let mut pending = Vec::new();
    while let Some(line) = read_message(&conn, &mut pending) {
        let args = split_args(&line);
        let answer = dnsproxy_answer(&args);
        // Failed lookups into supervisor.log: the guest only sees "no
        // address" whatever went wrong.
        if let Some(name) = blocked_name(&args) {
            eprintln!("nb-run: dnsproxyd: ad server {name} blocked");
        } else if !answer.starts_with(b"222") {
            eprintln!("nb-run: dnsproxyd: {line:?} failed");
        }
        if !send_all(&conn, &answer) {
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// Route netlink (rtnl)
// ---------------------------------------------------------------------------

/// One guest route netlink socket: each packet is a batch of requests.
fn rtnl_conn(conn: OwnedFd) {
    let mut buf = vec![0u8; 16384];
    loop {
        // SAFETY: valid buffer; a packet socket gives one packet per recv.
        let n = unsafe { libc::recv(raw(&conn), buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n <= 0 {
            if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        for packet in crate::rtnl::answer(&buf[..n as usize]) {
            // SAFETY: valid buffer.
            let r = unsafe { libc::send(raw(&conn), packet.as_ptr().cast(), packet.len(), 0) };
            if r < 0 {
                return;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// vold (Android 5, voldproto)
// ---------------------------------------------------------------------------

fn vold_conn(conn: OwnedFd, sdcard: &Path) {
    let mut pending = Vec::new();
    while let Some(line) = read_message(&conn, &mut pending) {
        let mut args = split_args(&line);
        if args.is_empty() {
            continue;
        }
        // FrameworkListener with sequence numbers: the first argument.
        let seq = args.remove(0);
        let lines =
            crate::voldproto::answer(&args, sdcard, &|p| std::fs::create_dir_all(p).is_ok());
        let mut out = Vec::new();
        for (c, text) in lines {
            out.extend_from_slice(format!("{c} {seq} {text} ").as_bytes());
        }
        if !send_all(&conn, &out) {
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// fwmarkd
// ---------------------------------------------------------------------------

/// One `FwmarkCommand` (12 bytes) per message, perhaps with a descriptor.
/// The answer is an `int` error code: always 0.
fn fwmark_conn(conn: OwnedFd) {
    loop {
        let mut buf = [0u8; 64];
        let mut iov = libc::iovec {
            iov_base: buf.as_mut_ptr().cast(),
            iov_len: buf.len(),
        };
        let mut ctl = [0u64; 8];
        // SAFETY: msghdr is plain data; buffers outlive the call.
        let n = unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = ctl.as_mut_ptr().cast();
            msg.msg_controllen = size_of_val(&ctl) as _;
            let n = libc::recvmsg(raw(&conn), &mut msg, libc::MSG_CMSG_CLOEXEC);
            // The socket the guest wants marked: nothing to do with it.
            let mut c = libc::CMSG_FIRSTHDR(&msg);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let count = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / 4;
                    for i in 0..count {
                        libc::close(libc::CMSG_DATA(c).cast::<i32>().add(i).read_unaligned());
                    }
                }
                c = libc::CMSG_NXTHDR(&msg, c);
            }
            n
        };
        if n <= 0 {
            break;
        }
        if !send_all(&conn, &0i32.to_ne_bytes()) {
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// netd
// ---------------------------------------------------------------------------

/// Which network the phone has, from the app's file: `None` for none. A
/// missing file (a guest started without the app) is a network.
fn phone_network(state: &Path) -> Option<String> {
    let text = std::fs::read_to_string(state).unwrap_or_default();
    match text.split_whitespace().next() {
        Some("0") => None,
        Some(n) => Some(n.to_string()),
        None => Some(String::new()),
    }
}

/// Tells Android 4.4's Ethernet tracker when the phone's network comes, goes
/// or changes, with netd's message about a cable (NetworkAgent, which
/// NestboxNet uses for this from Android 5, does not exist there). Ends with
/// the connection.
fn link_events(conn: OwnedFd, state: &Path) {
    let Some(dir) = state.parent() else { return };
    let Ok(cdir) = CString::new(dir.as_os_str().as_bytes()) else {
        return;
    };
    // SAFETY: plain syscalls with valid arguments.
    let watch = unsafe {
        let fd = libc::inotify_init1(libc::IN_CLOEXEC);
        if fd < 0 {
            return;
        }
        libc::inotify_add_watch(fd, cdir.as_ptr(), libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE);
        OwnedFd::from_raw_fd(fd)
    };
    let link = |up: bool| {
        let word = if up { "up" } else { "down" };
        send_all(
            &conn,
            format!("600 Iface linkstate eth0 {word}\0").as_bytes(),
        )
    };
    // The tracker starts connected whatever the phone has, and does not
    // listen before that: wait for it (its commands set the flag).
    TRACKER_UP.store(false, Ordering::Relaxed);
    let mut last = Some(phone_network(state).unwrap_or_default());
    loop {
        let up = TRACKER_UP.load(Ordering::Relaxed);
        let fd = |f: &OwnedFd, events| libc::pollfd {
            fd: raw(f),
            events,
            revents: 0,
        };
        // The connection only for its end (POLLHUP needs no asking).
        let mut p = [fd(&watch, libc::POLLIN), fd(&conn, 0)];
        // SAFETY: valid pollfds.
        let n = unsafe { libc::poll(p.as_mut_ptr(), 2, if up { -1 } else { 500 }) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if p[1].revents != 0 {
            return;
        }
        if p[0].revents != 0 {
            let mut buf = [0u8; 4096];
            // SAFETY: valid buffer.
            unsafe { libc::read(raw(&watch), buf.as_mut_ptr().cast(), buf.len()) };
        }
        let now = phone_network(state);
        if now == last || !TRACKER_UP.load(Ordering::Relaxed) {
            continue;
        }
        let mut ok = true;
        if last.is_some() {
            ok = link(false);
        }
        if now.is_some() {
            // Another network: apps' connections are broken, as on a phone.
            std::thread::sleep(std::time::Duration::from_millis(500));
            ok = ok && link(true);
        }
        if !ok {
            return;
        }
        last = now;
    }
}

fn netd_conn(conn: OwnedFd, log: &Path) {
    let mut logf = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .ok();
    let mut pending = Vec::new();
    while let Some(line) = read_message(&conn, &mut pending) {
        let mut args = split_args(&line);
        if args.is_empty() {
            continue;
        }
        // NativeDaemonConnector puts a sequence number first.
        let seq = args.remove(0);
        let lines = netd_answer(&args, NETD_ETH0.load(Ordering::Relaxed));
        // The last thing the tracker does when it connects.
        if args == ["resolver", "setdefaultif", "eth0"] {
            TRACKER_UP.store(true, Ordering::Relaxed);
        }
        if let Some(f) = logf.as_mut() {
            let _ = writeln!(
                f,
                "{} -> {}",
                args.join(" "),
                lines.last().map_or(0, |l| l.0)
            );
        }
        let mut out = Vec::new();
        for (c, text) in lines {
            out.extend_from_slice(format!("{c} {seq} {text}\0").as_bytes());
        }
        if !send_all(&conn, &out) {
            break;
        }
    }
}
