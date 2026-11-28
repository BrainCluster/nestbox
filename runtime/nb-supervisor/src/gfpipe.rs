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
//! - `clipboard`: handed to clipboard sharing (`clip`).
//! - `qemud:fingerprintlisten` and `qemud:gps`: their guest
//!   clients are threads that wait for events from the host and retry at
//!   once, forever, when the pipe closes (the fingerprint HAL in a tight loop that floods the log; the GPS HAL's
//!   state thread in system_server, which then uses a whole core). These
//!   connections are held open and never answered: no events.
//! - `qemud:sensors`: the emulator's sensors HAL asks `list-sensors` and
//!   reads a mask of the sensors the host has. It is answered 0, none, and
//!   held open (card E9: on end of file Android 9's sensors HAL reports a
//!   count of -1, which aborts it and then system_server). Real sensors are
//!   card D5.
//! - everything else: end of file on the guest's next read, which the
//!   guest's HALs treat as "no such host service". Its writes are read and
//!   dropped so that it never blocks or gets `SIGPIPE`.
//!
//! Add a service to `holds_open` when its client turns out to spin on end
//! of file; `nb-run run --boot --trace-binder` logs every service asked for.

use std::collections::{HashMap, VecDeque};
use std::os::fd::RawFd;

const MAX_NAME: usize = 256;

enum State {
    /// Collecting the service name.
    Naming(Vec<u8>),
    /// Named; incoming data is dropped.
    Sink,
    /// `qemud:sensors`: incoming data is read for `list-sensors`.
    Sensors,
}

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
    pub clip: crate::clip::Clip,
    pub trace: bool,
}

/// What to do with a connection once its service is known.
fn holds_open(service: &[u8]) -> bool {
    matches!(
        service,
        b"qemud:fingerprintlisten" | b"qemud:gps" | b"qemud:sensors"
    )
}

/// The answer to the sensors HAL's `list-sensors`: the mask 0, framed as
/// qemud messages are on the pipe (four hex digits of length, then the
/// payload).
const NO_SENSORS: &[u8] = b"00010";

/// Sends the descriptor `fd` over `sock` with a one-byte packet.
fn send_fd(sock: RawFd, fd: RawFd) -> bool {
    let byte = [1u8];
    let mut iov = libc::iovec {
        iov_base: byte.as_ptr().cast_mut().cast(),
        iov_len: 1,
    };
    let mut ctl = [0u64; 4];
    // SAFETY: msghdr is plain data; ctl has room for one descriptor and is
    // 8-byte aligned.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = ctl.as_mut_ptr().cast();
        msg.msg_controllen = libc::CMSG_SPACE(4) as _;
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(4) as _;
        libc::CMSG_DATA(c).cast::<i32>().write_unaligned(fd);
        libc::sendmsg(sock, &msg, libc::MSG_NOSIGNAL) == 1
    }
}

impl Hub {
    /// `listener` is a listening, non-blocking stream socket; `gl_listener`
    /// a listening `SOCK_SEQPACKET` socket for the renderer, or -1; `ep` the
    /// epoll descriptor of the supervisor's loop.
    /// `clip_listener`: the `run/clip` socket (`clip::Clip::new`).
    pub fn new(listener: RawFd, gl_listener: RawFd, clip_listener: RawFd, ep: RawFd) -> Hub {
        let h = Hub {
            listener,
            gl_listener,
            ep,
            conns: HashMap::new(),
            renderer: -1,
            waiting: VecDeque::new(),
            clip: crate::clip::Clip::new(clip_listener, ep),
            trace: false,
        };
        h.watch(listener);
        if gl_listener >= 0 {
            h.watch(gl_listener);
        }
        h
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

    fn drop_renderer(&mut self) {
        if self.renderer >= 0 {
            // SAFETY: closing a descriptor the hub owns.
            unsafe { libc::close(self.renderer) };
            self.renderer = -1;
        }
    }

    /// True if `fd` belongs to the hub; the event has then been handled.
    pub fn on_readable(&mut self, fd: RawFd) -> bool {
        if fd == self.listener {
            loop {
                // SAFETY: accepting on our own listener.
                let c = unsafe {
                    libc::accept4(
                        self.listener,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                    )
                };
                if c < 0 {
                    break;
                }
                self.conns.insert(c, State::Naming(Vec::new()));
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
        if self.clip.on_readable(fd) {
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
                if service == b"clipboard" {
                    // Still watched; from here on clip reads it.
                    self.conns.remove(&fd);
                    self.clip.attach_guest(fd);
                    break;
                }
                if !hold {
                    // SAFETY: half-close of our own socket.
                    unsafe { libc::shutdown(fd, libc::SHUT_WR) };
                }
                let state = if service == b"qemud:sensors" {
                    State::Sensors
                } else {
                    State::Sink
                };
                self.conns.insert(fd, state);
                continue;
            }
            // SAFETY: valid buffer.
            let r = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
                break;
            }
            if r <= 0 {
                self.conns.remove(&fd);
                // SAFETY: closing a descriptor the hub owns; this also
                // removes it from the epoll set.
                unsafe { libc::close(fd) };
                break;
            }
            if matches!(self.conns.get(&fd), Some(State::Sensors))
                && buf[..r as usize].windows(12).any(|w| w == b"list-sensors")
            {
                // SAFETY: a short write to our own socket.
                unsafe {
                    libc::send(
                        fd,
                        NO_SENSORS.as_ptr().cast(),
                        NO_SENSORS.len(),
                        libc::MSG_NOSIGNAL,
                    )
                };
            }
        }
        true
    }
}
