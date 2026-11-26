//! Clipboard sharing (card X3, docs/specs/clipboard-keyboard.md): the
//! guest's `clipboard` pipe connection on one side (`clipproto`), clients
//! of the `run/clip` socket (the app, `nb-run clip`) on the other. Runs in
//! the supervisor's epoll loop; owned by the pipe hub, which hands over the
//! guest's connection once it has named the service.

use crate::clipproto::{self, Deframer};
use nb_abi::devipc::CLIP_TAG;
use std::os::fd::RawFd;

/// `text` as a packet on the `clip` socket.
fn packet(text: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(1 + text.len());
    p.push(CLIP_TAG);
    p.extend_from_slice(text);
    p
}

pub struct Clip {
    listener: RawFd,
    ep: RawFd,
    clients: Vec<RawFd>,
    /// system_server's connection; a new one replaces the old.
    guest: RawFd,
    deframer: Deframer,
    /// The clipboard as last set by either side.
    current: Vec<u8>,
    pub trace: bool,
}

fn close(fd: RawFd) {
    // SAFETY: closing a descriptor the caller owns; this also removes it
    // from the epoll set.
    unsafe { libc::close(fd) };
}

/// Writes all of `data` to the non-blocking stream `fd`, waiting up to a
/// second for room each time.
fn write_all(fd: RawFd, mut data: &[u8]) -> bool {
    while !data.is_empty() {
        // SAFETY: valid buffer.
        let r = unsafe { libc::send(fd, data.as_ptr().cast(), data.len(), libc::MSG_NOSIGNAL) };
        if r > 0 {
            data = &data[r as usize..];
            continue;
        }
        if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
            let mut p = libc::pollfd {
                fd,
                events: libc::POLLOUT,
                revents: 0,
            };
            // SAFETY: one valid pollfd.
            if unsafe { libc::poll(&mut p, 1, 1000) } == 1 {
                continue;
            }
        }
        return false;
    }
    true
}

impl Clip {
    /// `listener`: the listening, non-blocking `SOCK_SEQPACKET` socket at
    /// `run/clip`; `ep`: the supervisor loop's epoll descriptor.
    pub fn new(listener: RawFd, ep: RawFd) -> Clip {
        let c = Clip {
            listener,
            ep,
            clients: Vec::new(),
            guest: -1,
            deframer: Deframer::default(),
            current: Vec::new(),
            trace: false,
        };
        c.watch(listener);
        c
    }

    fn watch(&self, fd: RawFd) {
        let mut ev = libc::epoll_event {
            events: libc::EPOLLIN as u32,
            u64: fd as u64,
        };
        // SAFETY: valid epoll descriptor and event.
        unsafe { libc::epoll_ctl(self.ep, libc::EPOLL_CTL_ADD, fd, &mut ev) };
    }

    /// Takes over the guest's `clipboard` connection, already watched by
    /// the loop. Whatever the host set before goes to the guest at once.
    pub fn attach_guest(&mut self, fd: RawFd) {
        if self.guest >= 0 {
            close(self.guest);
        }
        self.guest = fd;
        self.deframer = Deframer::default();
        if self.trace {
            eprintln!("nb-run: guest clipboard connected");
        }
        if !self.current.is_empty() && !write_all(fd, &clipproto::frame(&self.current)) {
            self.drop_guest();
        }
    }

    fn drop_guest(&mut self) {
        if self.guest >= 0 {
            close(self.guest);
            self.guest = -1;
        }
    }

    /// Sends `text` to every client but `except`; drops clients that fail.
    fn broadcast(&mut self, text: &[u8], except: RawFd) {
        let text = packet(text);
        self.clients.retain(|&c| {
            if c == except {
                return true;
            }
            // SAFETY: valid buffer. A full client loses the packet.
            let r = unsafe {
                libc::send(
                    c,
                    text.as_ptr().cast(),
                    text.len(),
                    libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
                )
            };
            let keep =
                r >= 0 || std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock;
            if !keep {
                close(c);
            }
            keep
        });
    }

    /// True if `fd` belongs to clipboard sharing; the event has then been
    /// handled.
    pub fn on_readable(&mut self, fd: RawFd) -> bool {
        if fd == self.listener {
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
                let size = (nb_abi::devipc::CLIP_MAX + 4096) as libc::c_int;
                // SAFETY: setsockopt with a valid int; send a valid buffer.
                unsafe {
                    libc::setsockopt(
                        c,
                        libc::SOL_SOCKET,
                        libc::SO_SNDBUF,
                        (&size as *const libc::c_int).cast(),
                        size_of::<libc::c_int>() as _,
                    );
                    let p = packet(&self.current);
                    libc::send(c, p.as_ptr().cast(), p.len(), libc::MSG_NOSIGNAL);
                }
                self.clients.push(c);
                self.watch(c);
            }
            return true;
        }
        if fd == self.guest {
            let mut buf = [0u8; 16384];
            loop {
                // SAFETY: valid buffer.
                let r = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
                if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock
                {
                    break;
                }
                if r <= 0 {
                    self.drop_guest();
                    break;
                }
                match self.deframer.push(&buf[..r as usize]) {
                    Ok(texts) => {
                        for t in texts {
                            if self.trace {
                                eprintln!("nb-run: guest copied {} bytes", t.len());
                            }
                            self.broadcast(&t, -1);
                            self.current = t;
                        }
                    }
                    Err(e) => {
                        eprintln!("nb-run: guest clipboard out of step ({e:?}); closed");
                        self.drop_guest();
                        break;
                    }
                }
            }
            return true;
        }
        if !self.clients.contains(&fd) {
            return false;
        }
        let mut buf = vec![0u8; nb_abi::devipc::CLIP_MAX + 2];
        loop {
            // SAFETY: valid buffer; MSG_TRUNC returns the packet's full
            // length.
            let r = unsafe {
                libc::recv(
                    fd,
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    libc::MSG_DONTWAIT | libc::MSG_TRUNC,
                )
            };
            if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
                break;
            }
            if r <= 0 {
                self.clients.retain(|&c| c != fd);
                close(fd);
                break;
            }
            let Some((&CLIP_TAG, body)) = buf[..(r as usize).min(buf.len())].split_first() else {
                continue;
            };
            let text = clipproto::limit(body).to_vec();
            if self.trace {
                eprintln!("nb-run: host pasted {} bytes", text.len());
            }
            if self.guest >= 0 && !write_all(self.guest, &clipproto::frame(&text)) {
                self.drop_guest();
            }
            self.broadcast(&text, fd);
            self.current = text;
        }
        true
    }
}
