//! Host side of the emulator pipe device (card G1). The shim connects one
//! stream socket per `open("/dev/goldfish_pipe")`; the guest's first write
//! is `pipe:<service>\0`.
//!
//! What a connection gets depends on the service:
//!
//! - `opengles`, when the guest runs with GPU rendering: the connection is
//!   handed to the renderer in the app. The renderer connects to the `gl`
//!   socket; each guest connection is sent to it as a descriptor
//!   (`SCM_RIGHTS` on a one-byte packet) and closed here, so guest and
//!   renderer talk directly. Connections that arrive before the renderer
//!   has connected wait in a queue.
//! - `refcount`, with GPU rendering (Android 11's gralloc, card E11): the
//!   guest writes the handle of a color buffer it created and keeps the
//!   connection open, in every process the buffer reaches, until it frees
//!   the buffer; when the last copy closes, the hub closes the color buffer
//!   (`rcCloseColorBuffer`) over a renderer connection of its own.
//! - `clipboard`: handed to clipboard sharing (`clip`).
//! - `GLProcessPipe`: the guest's GL library writes a 32-bit confirmation
//!   and reads a 64-bit id for its process, which it then gives the
//!   renderer (`rcSetPuid`). Each connection gets a new id and is held
//!   open. Android 12's library retries the read forever on end of file
//!   (surfaceflinger never came up, card E11); 11's gave up.
//! - `qemud:fingerprintlisten`: its guest client is a thread that waits for
//!   events from the host and retries at once, forever, when the pipe closes
//!   (a tight loop that floods the log). The connection is held open and
//!   never answered: no events.
//! - `qemud:gps`: handed to the simulated GPS (`gps`): with a simulated
//!   position (`--gps LAT,LNG,ALT`) the connection gets NMEA sentences once
//!   a second; without one it is held open and never answered, as before.
//!   Its client is a thread that retries at once, forever, when the pipe
//!   closes (the GPS HAL's state thread in system_server, which then uses a
//!   whole core).
//! - `qemud:sensors`: handed to the motion sensors (`sensors`, card D5).
//!   Every connection is answered and held open, even without sensors
//!   (card E9: on end of file Android 9's sensors HAL reports a count of
//!   -1, which aborts it and then system_server).
//! - `qemud:boot-properties` and `QemuMiscPipe`: `qemu-props`, which the
//!   emulator tells its boot properties. It gets the end of the list at
//!   once, then reports its heartbeat on the second pipe and waits for an
//!   answer. On end of file Android 11 to 13's library reads again for
//!   ever, a whole core.
//! - `qemud:camera`: the camera HAL asks for the list of the host's cameras.
//!   It gets an empty one. On end of file Android 11's library reads again
//!   for ever, a whole core, and cameraserver waits for the camera provider.
//! - `qemud:gsm`: Android 11's radio daemon talks to the emulator's modem.
//!   It gets one that is on and has no SIM card (`modem_answer`). On end of
//!   file it opened the pipe again every second, and each time the phone app
//!   read its SIM cards anew.
//! - `nestbox:fuse` and `nestbox:appfuse:<mount>/<file>:<flags>`: the
//!   shim's `/dev/fuse` and the opens of AppFuse's files (`appfuse`).
//! - everything else: end of file on the guest's next read, which the
//!   guest's HALs treat as "no such host service". Its writes are read and
//!   dropped so that it never blocks or gets `SIGPIPE`.
//!
//! The hub also listens on the guest's `@jdwp-control` where the profile says
//! so (`jdwp_listen`): there is no adbd, and nothing is ever sent there.
//!
//! Add a service to `holds_open` when its client turns out to spin on end
//! of file; `nb-run run --boot --trace-binder` logs every service asked for.

use std::collections::{HashMap, VecDeque};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};

const MAX_NAME: usize = 256;

enum State {
    /// Collecting the service name.
    Naming(Vec<u8>),
    /// Named; incoming data is dropped.
    Sink,
    /// A `refcount` connection: the color buffer handle, as it arrives.
    Refcount(Vec<u8>),
    /// A `qemud:gsm` connection: the command so far.
    Modem(Vec<u8>),
    /// A `GLProcessPipe` connection: its confirmation, as it arrives.
    ProcessPipe(Vec<u8>),
}

/// `OP_rcCloseColorBuffer` of the render control protocol.
const OP_RC_CLOSE_COLOR_BUFFER: u32 = 10014;

pub struct Hub {
    listener: RawFd,
    /// Where the renderer connects; -1 without GPU rendering.
    gl_listener: RawFd,
    ep: RawFd,
    conns: HashMap<RawFd, State>,
    /// The renderer's connection, once it has one.
    renderer: RawFd,
    /// `opengles` connections waiting for the renderer.
    waiting: VecDeque<RawFd>,
    /// The hub's own connection to the renderer (`refcount`), or -1.
    rc: RawFd,
    /// The guest's `@jdwp-control`, or -1.
    jdwp: RawFd,
    /// The last id given to a guest process (`GLProcessPipe`).
    puid: u64,
    fuse: crate::appfuse::AppFuse,
    pub clip: crate::clip::Clip,
    pub sensors: crate::sensors::Sensors,
    /// The GPS (simulated `--gps` or host `--gps-host`) and the guest's API
    /// level, if one was given.
    pub gps: Option<crate::gps::Gps>,
    /// Host GPS: reads the phone's fixes from `run/gps`.
    pub gps_host: Option<crate::gps::HostListener>,
    pub trace: bool,
}

/// A socket for `jdwp_listen`, or -1.
pub fn jdwp_socket() -> RawFd {
    let ty = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
    // SAFETY: plain syscall.
    unsafe { libc::socket(libc::AF_UNIX, ty, 0) }
}

/// Listens on `fd` where adbd would: `@jdwp-control` in the abstract
/// namespace of the guest whose init is this process (nb-shim's
/// `abstract_prefix`). Called by that process because the kernel names the
/// one that listens as the peer, and the guest's processes only trust root.
pub fn jdwp_listen(fd: RawFd) {
    // SAFETY: plain syscalls on our own socket; the address is plain data
    // and has room for the name after its leading NUL.
    unsafe {
        let name = format!("nb{}:jdwp-control", libc::getpid());
        let mut a: libc::sockaddr_un = std::mem::zeroed();
        a.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (d, s) in a.sun_path[1..].iter_mut().zip(name.bytes()) {
            *d = s as _;
        }
        let len = size_of::<libc::sa_family_t>() + 1 + name.len();
        if libc::bind(fd, (&raw const a).cast(), len as _) < 0 || libc::listen(fd, 64) < 0 {
            eprintln!("nb-run: @{name}: {}", std::io::Error::last_os_error());
        }
    }
}

/// What to do with a connection once its service is known.
fn holds_open(service: &[u8]) -> bool {
    matches!(
        service,
        b"qemud:fingerprintlisten" | b"qemud:gps" | BOOT_PROPERTIES | b"QemuMiscPipe" | CAMERA
    )
}

const FUSE: &[u8] = b"nestbox:fuse";
const APPFUSE: &[u8] = b"nestbox:appfuse:";

const BOOT_PROPERTIES: &[u8] = b"qemud:boot-properties";

/// The end of `qemu-props`' list: a qemud frame with a single NUL.
const NO_MORE_PROPERTIES: &[u8] = b"0001\0";

const CAMERA: &[u8] = b"qemud:camera";

/// The answer to the camera HAL's `list`: the length of the rest in eight
/// hexadecimal digits, then success with a list of no cameras (a lone end of
/// line; the HAL reads the list as a C string).
const NO_CAMERAS: &[u8] = b"00000005ok:\n\0";

const MODEM: &[u8] = b"qemud:gsm";

/// The modem's answer to one AT command: on, without a SIM card. `OK` alone
/// for a query means "no information" to the radio library, which reports an
/// error for it; it waits for ever for a command without a final line.
fn modem_answer(command: &[u8]) -> &'static [u8] {
    match command {
        b"AT+CFUN?" => b"+CFUN: 1\rOK\r",
        // SIM not inserted.
        b"AT+CPIN?" => b"+CME ERROR: 10\r",
        _ => b"OK\r",
    }
}

/// Sends the descriptor `fd` over `sock` with a one-byte packet.
fn send_fd(sock: RawFd, fd: RawFd) -> bool {
    send_with_fd(sock, &[1], Some(fd))
}

/// Sends `data`, with the descriptor `fd` if there is one.
pub fn send_with_fd(sock: RawFd, data: &[u8], fd: Option<RawFd>) -> bool {
    let mut iov = libc::iovec {
        iov_base: data.as_ptr().cast_mut().cast(),
        iov_len: data.len(),
    };
    let mut ctl = [0u64; 4];
    // SAFETY: msghdr is plain data; ctl has room for one descriptor and is
    // 8-byte aligned.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        if let Some(fd) = fd {
            msg.msg_control = ctl.as_mut_ptr().cast();
            msg.msg_controllen = libc::CMSG_SPACE(4) as _;
            let c = libc::CMSG_FIRSTHDR(&msg);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(4) as _;
            libc::CMSG_DATA(c).cast::<i32>().write_unaligned(fd);
        }
        libc::sendmsg(sock, &msg, libc::MSG_NOSIGNAL) == data.len() as isize
    }
}

impl Hub {
    /// `listener` is a listening, non-blocking stream socket; `gl_listener`
    /// a listening `SOCK_SEQPACKET` socket for the renderer, or -1; `ep` the
    /// epoll descriptor of the supervisor's loop.
    /// `clip_listener`: the `run/clip` socket (`clip::Clip::new`);
    /// `sensors`: the motion sensors, on the same epoll descriptor; `dir`:
    /// the container's `run` directory.
    pub fn new(
        listener: RawFd,
        gl_listener: RawFd,
        clip_listener: RawFd,
        sensors: crate::sensors::Sensors,
        ep: RawFd,
        dir: std::path::PathBuf,
    ) -> Hub {
        let h = Hub {
            listener,
            gl_listener,
            ep,
            conns: HashMap::new(),
            renderer: -1,
            waiting: VecDeque::new(),
            rc: -1,
            jdwp: -1,
            puid: 0,
            fuse: crate::appfuse::AppFuse::new(dir),
            clip: crate::clip::Clip::new(clip_listener, ep),
            sensors,
            gps: None,
            gps_host: None,
            trace: false,
        };
        h.watch(listener);
        if gl_listener >= 0 {
            h.watch(gl_listener);
        }
        h
    }

    /// Accepts and ignores the guest's debuggable processes on `listener`
    /// (`jdwp_socket`).
    pub fn serve_jdwp(&mut self, listener: RawFd) {
        self.jdwp = listener;
        self.watch(listener);
    }

    fn watch(&self, fd: RawFd) {
        let mut ev = libc::epoll_event {
            events: libc::EPOLLIN as u32,
            u64: fd as u64,
        };
        // SAFETY: valid epoll descriptor and event.
        unsafe { libc::epoll_ctl(self.ep, libc::EPOLL_CTL_ADD, fd, &mut ev) };
    }

    fn unwatch(&self, fd: RawFd) {
        // SAFETY: valid epoll descriptor; a null event is allowed for DEL.
        unsafe { libc::epoll_ctl(self.ep, libc::EPOLL_CTL_DEL, fd, std::ptr::null_mut()) };
    }

    /// Hands queued guest GL connections to the renderer.
    fn feed_renderer(&mut self) {
        while self.renderer >= 0 {
            let Some(fd) = self.waiting.pop_front() else {
                break;
            };
            if send_fd(self.renderer, fd) {
                // SAFETY: the renderer has its own copy now.
                unsafe { libc::close(fd) };
            } else {
                // The renderer went away; keep the connection for the next.
                self.waiting.push_front(fd);
                self.unwatch(self.renderer);
                self.drop_renderer();
            }
        }
    }

    /// Closes color buffer `handle` in the renderer, as a guest would.
    fn close_color_buffer(&mut self, handle: u32) {
        for _ in 0..2 {
            if self.rc < 0 {
                let mut sv = [-1; 2];
                // SAFETY: valid output array.
                let r = unsafe {
                    libc::socketpair(
                        libc::AF_UNIX,
                        libc::SOCK_STREAM | libc::SOCK_CLOEXEC,
                        0,
                        sv.as_mut_ptr(),
                    )
                };
                if r < 0 {
                    return;
                }
                // Every connection opens with four bytes of client flags.
                // SAFETY: our own socket, a valid buffer.
                unsafe { libc::send(sv[0], [0u8; 4].as_ptr().cast(), 4, libc::MSG_NOSIGNAL) };
                self.rc = sv[0];
                self.waiting.push_back(sv[1]);
                self.feed_renderer();
            }
            let mut pkt = [0u8; 12];
            pkt[0..4].copy_from_slice(&OP_RC_CLOSE_COLOR_BUFFER.to_le_bytes());
            pkt[4..8].copy_from_slice(&12u32.to_le_bytes());
            pkt[8..12].copy_from_slice(&handle.to_le_bytes());
            // SAFETY: our own socket, a valid buffer.
            let n = unsafe { libc::send(self.rc, pkt.as_ptr().cast(), 12, libc::MSG_NOSIGNAL) };
            if n == 12 {
                return;
            }
            // That renderer is gone: start over with the current one.
            // SAFETY: closing a descriptor the hub owns.
            unsafe { libc::close(self.rc) };
            self.rc = -1;
        }
    }

    fn drop_renderer(&mut self) {
        if self.renderer >= 0 {
            // SAFETY: closing a descriptor the hub owns.
            unsafe { libc::close(self.renderer) };
            self.renderer = -1;
        }
    }

    /// True if `fd` belongs to the hub; the event has then been handled.
    pub fn on_readable(&mut self, fd: RawFd) -> bool {
        if fd == self.listener || fd == self.jdwp {
            loop {
                // SAFETY: accepting on our own listener.
                let c = unsafe {
                    libc::accept4(
                        fd,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                    )
                };
                if c < 0 {
                    break;
                }
                let state = if fd == self.jdwp {
                    State::Sink
                } else {
                    State::Naming(Vec::new())
                };
                self.conns.insert(c, state);
                self.watch(c);
            }
            return true;
        }
        if fd == self.gl_listener {
            // SAFETY: accepting on our own listener.
            let c = unsafe {
                libc::accept4(
                    fd,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_CLOEXEC,
                )
            };
            if c >= 0 {
                // A new renderer replaces the old one.
                if self.renderer >= 0 {
                    self.unwatch(self.renderer);
                    self.drop_renderer();
                }
                self.renderer = c;
                self.watch(c);
                if self.trace {
                    eprintln!(
                        "nb-run: renderer connected, {} guest GL connections waiting",
                        self.waiting.len()
                    );
                }
                self.feed_renderer();
            }
            return true;
        }
        if fd == self.renderer {
            // The renderer sends nothing; readable means it closed.
            self.unwatch(fd);
            self.drop_renderer();
            return true;
        }
        if self.clip.on_readable(fd) || self.sensors.on_readable(fd) {
            return true;
        }
        if self.gps_host.as_mut().is_some_and(|h| h.on_readable(fd)) {
            return true;
        }
        if !self.conns.contains_key(&fd) {
            return false;
        }
        let mut buf = [0u8; 4096];
        loop {
            if let Some(State::Naming(name)) = self.conns.get_mut(&fd) {
                // Take the name and not a byte more: what follows it belongs
                // to the service.
                // SAFETY: valid buffer of at least MAX_NAME bytes.
                let r =
                    unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), MAX_NAME, libc::MSG_PEEK) };
                if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock
                {
                    break;
                }
                if r <= 0 {
                    self.conns.remove(&fd);
                    // SAFETY: closing a descriptor the hub owns.
                    unsafe { libc::close(fd) };
                    break;
                }
                let peeked = &buf[..r as usize];
                let end = peeked.iter().position(|&b| b == 0);
                let take = end.map_or(peeked.len(), |i| i + 1);
                name.extend_from_slice(&peeked[..end.unwrap_or(peeked.len())]);
                let done = end.is_some() || name.len() >= MAX_NAME;
                let service = name.strip_prefix(b"pipe:").unwrap_or(name).to_vec();
                // SAFETY: consuming bytes that were just peeked.
                unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), take, 0) };
                if !done {
                    continue;
                }
                let gl = service == b"opengles" && self.gl_listener >= 0;
                let hold = holds_open(&service);
                if self.trace {
                    eprintln!(
                        "nb-run: pipe service {:?}: {}",
                        String::from_utf8_lossy(&service),
                        if gl {
                            "to the renderer"
                        } else if service == b"clipboard" {
                            "clipboard sharing"
                        } else if service == b"qemud:sensors" {
                            "motion sensors"
                        } else if service == b"qemud:gps" {
                            if self.gps.is_some() {
                                "GPS"
                            } else {
                                "held open"
                            }
                        } else if service == b"refcount" && self.gl_listener >= 0 {
                            "color buffer reference"
                        } else if service == b"GLProcessPipe" {
                            "process id"
                        } else if service == MODEM {
                            "modem without a SIM card"
                        } else if service == FUSE || service.starts_with(APPFUSE) {
                            "FUSE"
                        } else if hold {
                            "held open"
                        } else {
                            "not available"
                        }
                    );
                }
                if gl {
                    // From here on the renderer reads this connection.
                    self.conns.remove(&fd);
                    self.unwatch(fd);
                    // The renderer expects a blocking socket.
                    // SAFETY: fcntl on our own descriptor.
                    unsafe {
                        let fl = libc::fcntl(fd, libc::F_GETFL);
                        libc::fcntl(fd, libc::F_SETFL, fl & !libc::O_NONBLOCK);
                    }
                    self.waiting.push_back(fd);
                    self.feed_renderer();
                    break;
                }
                if service == FUSE || service.starts_with(APPFUSE) {
                    self.conns.remove(&fd);
                    self.unwatch(fd);
                    // SAFETY: the hub's own descriptor, given away here.
                    let conn = unsafe { OwnedFd::from_raw_fd(fd) };
                    match service.strip_prefix(APPFUSE) {
                        Some(f) => self.fuse.open_file(conn, &String::from_utf8_lossy(f)),
                        None => self.fuse.open_device(conn),
                    }
                    break;
                }
                if service == b"refcount" && self.gl_listener >= 0 {
                    self.conns.insert(fd, State::Refcount(Vec::new()));
                    continue;
                }
                if service == b"GLProcessPipe" {
                    self.conns.insert(fd, State::ProcessPipe(Vec::new()));
                    continue;
                }
                if service == MODEM {
                    self.conns.insert(fd, State::Modem(Vec::new()));
                    continue;
                }
                if service == b"clipboard" {
                    // Still watched; from here on clip reads it.
                    self.conns.remove(&fd);
                    self.clip.attach_guest(fd);
                    break;
                }
                if service == b"qemud:sensors" {
                    // Still watched; from here on the sensors read it.
                    self.conns.remove(&fd);
                    self.sensors.attach_guest(fd);
                    break;
                }
                if service == b"qemud:gps"
                    && let Some(gps) = self.gps.clone()
                {
                    // Still watched and held open; a thread of its own sends
                    // the NMEA sentences on a duplicate of the descriptor.
                    // SAFETY: dup of our own descriptor; closed when the
                    // thread ends.
                    let dup = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
                    if dup >= 0 {
                        crate::gps::stream(dup, gps);
                    }
                    self.conns.insert(fd, State::Sink);
                    continue;
                }
                let greeting = match &service[..] {
                    BOOT_PROPERTIES => NO_MORE_PROPERTIES.to_vec(),
                    CAMERA => NO_CAMERAS.to_vec(),
                    _ => Vec::new(),
                };
                if !greeting.is_empty() {
                    let (p, n) = (greeting.as_ptr().cast(), greeting.len());
                    // SAFETY: valid buffer; a new connection has room for it.
                    unsafe { libc::send(fd, p, n, libc::MSG_NOSIGNAL) };
                }
                if !hold {
                    // SAFETY: half-close of our own socket.
                    unsafe { libc::shutdown(fd, libc::SHUT_WR) };
                }
                self.conns.insert(fd, State::Sink);
                continue;
            }
            // SAFETY: valid buffer.
            let r = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
                break;
            }
            if r <= 0 {
                if let Some(State::Refcount(h)) = self.conns.remove(&fd)
                    && let Ok(h) = <[u8; 4]>::try_from(&h[..])
                {
                    self.close_color_buffer(u32::from_le_bytes(h));
                }
                // SAFETY: closing a descriptor the hub owns; this also
                // removes it from the epoll set.
                unsafe { libc::close(fd) };
                break;
            }
            match self.conns.get_mut(&fd) {
                Some(State::Refcount(h)) => {
                    let more = (4 - h.len().min(4)).min(r as usize);
                    h.extend_from_slice(&buf[..more]);
                }
                Some(State::Modem(c)) => {
                    for &b in &buf[..r as usize] {
                        match b {
                            b'\r' | b'\n' if c.is_empty() => {}
                            b'\r' | b'\n' => {
                                let a = modem_answer(c);
                                c.clear();
                                // SAFETY: our own socket, a valid buffer.
                                unsafe {
                                    libc::send(fd, a.as_ptr().cast(), a.len(), libc::MSG_NOSIGNAL)
                                };
                            }
                            _ if c.len() < MAX_NAME => c.push(b),
                            _ => {}
                        }
                    }
                }
                Some(State::ProcessPipe(c)) => {
                    c.extend_from_slice(&buf[..(4 - c.len()).min(r as usize)]);
                    if c.len() == 4 {
                        self.puid += 1;
                        let id = self.puid.to_le_bytes();
                        // Eight bytes fit in an empty socket buffer.
                        // SAFETY: our own socket, a valid buffer.
                        unsafe { libc::send(fd, id.as_ptr().cast(), 8, libc::MSG_NOSIGNAL) };
                        self.conns.insert(fd, State::Sink);
                    }
                }
                _ => {}
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modem_and_camera_answers() {
        assert_eq!(modem_answer(b"AT+CPIN?"), b"+CME ERROR: 10\r");
        for c in [&b"ATE0Q0V1"[..], b"AT+CFUN?", b"AT+COPS?"] {
            assert!(modem_answer(c).ends_with(b"OK\r"));
        }
        // The length covers what follows it.
        let len = std::str::from_utf8(&NO_CAMERAS[..8]).unwrap();
        let len = usize::from_str_radix(len, 16).unwrap();
        assert_eq!(len, NO_CAMERAS.len() - 8);
    }
}
