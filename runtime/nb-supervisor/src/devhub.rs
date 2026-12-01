//! Display and input hub (docs/specs/display-input.md).
//!
//! Owns the framebuffer memfd and two sockets in the container's `run`
//! directory:
//!
//! - `dev`: guest processes (through the shim) fetch the framebuffer, or
//!   become readers of the virtual input device;
//! - `host`: the app's display gets the framebuffer and sends input events.
//!
//! Events from the host are stamped with `CLOCK_MONOTONIC` and sent as one
//! packet of `struct input_event` to every guest reader.

use crate::inputenc::{decode, encode};
use nb_abi::devipc::*;
use std::collections::HashMap;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

enum Kind {
    /// A shim connection that has not named its device yet.
    DevNew,
    /// The guest's end of the input device; `wide` for 64-bit readers.
    Sink {
        wide: bool,
    },
    /// A writer of `/dev/log/<buffer>` (card E4), opened by `pid`.
    LogWriter {
        buf: usize,
        pid: i32,
    },
    Host,
}

pub struct DevHub {
    dev_listener: RawFd,
    host_listener: RawFd,
    ep: RawFd,
    fb: OwnedFd,
    conns: HashMap<RawFd, Kind>,
    audio: crate::audio::Audio,
    display: Display,
    log: crate::logger::Logger,
}

fn fb_info(d: &Display) -> FbInfo {
    FbInfo {
        magic: FB_INFO_MAGIC,
        width: d.width,
        height: d.height,
        smem_len: d.smem_len(),
    }
}

/// Sends the framebuffer's description with the descriptor `fd` attached.
fn send_fb(sock: RawFd, fd: RawFd, d: &Display) {
    let info = fb_info(d);
    let mut iov = libc::iovec {
        iov_base: (&info as *const FbInfo).cast_mut().cast(),
        iov_len: size_of::<FbInfo>(),
    };
    // SAFETY: CMSG_SPACE is a pure computation.
    let space = unsafe { libc::CMSG_SPACE(4) } as usize;
    let mut ctl = [0u64; 4];
    // SAFETY: msghdr is plain data; ctl has room for one descriptor
    // (CMSG_SPACE(4) is 24 bytes) and is 8-byte aligned.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = ctl.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(4) as _;
        libc::CMSG_DATA(c).cast::<i32>().write_unaligned(fd);
        libc::sendmsg(sock, &msg, libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT);
    }
}

/// Sends `data` with descriptor `fd` attached.
fn send_fd(sock: RawFd, data: &[u8], fd: RawFd) {
    let mut iov = libc::iovec {
        iov_base: data.as_ptr().cast_mut().cast(),
        iov_len: data.len(),
    };
    // SAFETY: CMSG_SPACE is a pure computation.
    let space = unsafe { libc::CMSG_SPACE(4) } as usize;
    let mut ctl = [0u64; 4];
    // SAFETY: as in send_fb.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = ctl.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(4) as _;
        libc::CMSG_DATA(c).cast::<i32>().write_unaligned(fd);
        libc::sendmsg(sock, &msg, libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT);
    }
}

/// The process at the other end of a connection.
fn peer_pid(fd: RawFd) -> i32 {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: valid output buffer.
    unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    cred.pid
}

/// Receives one packet, with the sending process's pid when the socket has
/// `SO_PASSCRED` on (log writers: the descriptor is shared by every
/// process forked from the one that opened it, zygote's children above all).
fn recv_from(fd: RawFd, buf: &mut [u8]) -> (isize, Option<i32>) {
    // SAFETY: plain data; the buffers outlive the call; cmsg access goes
    // through the libc macros within `control`.
    unsafe {
        let mut iov = libc::iovec {
            iov_base: buf.as_mut_ptr().cast(),
            iov_len: buf.len(),
        };
        let mut control = [0u64; 8];
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = size_of_val(&control) as _;
        let r = libc::recvmsg(fd, &mut msg, libc::MSG_CMSG_CLOEXEC);
        if r < 0 {
            return (r as isize, None);
        }
        let mut pid = None;
        let mut c = libc::CMSG_FIRSTHDR(&msg);
        while !c.is_null() {
            if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_CREDENTIALS {
                let cred = libc::CMSG_DATA(c).cast::<libc::ucred>().read_unaligned();
                pid = Some(cred.pid);
            } else if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                // Nobody sends descriptors here: close any.
                let n = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / 4;
                for i in 0..n {
                    libc::close(libc::CMSG_DATA(c).cast::<i32>().add(i).read_unaligned());
                }
            }
            c = libc::CMSG_NXTHDR(&msg, c);
        }
        (r as isize, pid)
    }
}

/// Events per packet to a guest reader.
const MAX_EVENTS_PER_PACKET: usize = 64;
/// How long a full queue may hold up the supervisor before the reader is
/// given up on. The kernel queues only about ten packets on such a socket,
/// and a lost report can be the one that lifts a finger.
const SEND_PATIENCE_MS: i32 = 200;

/// Sends one packet, waiting for room in the receiver's queue. False if
/// the receiver is gone or stuck.
fn send_all(fd: RawFd, buf: &[u8]) -> bool {
    let mut waited = 0;
    loop {
        // SAFETY: valid buffer.
        let r = unsafe {
            libc::send(
                fd,
                buf.as_ptr().cast(),
                buf.len(),
                libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
            )
        };
        if r >= 0 {
            return true;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock
            || waited >= SEND_PATIENCE_MS
        {
            return false;
        }
        let mut p = libc::pollfd {
            fd,
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: valid pollfd.
        unsafe { libc::poll(&mut p, 1, 10) };
        waited += 10;
    }
}

impl DevHub {
    /// `dev_listener` and `host_listener` are listening, non-blocking
    /// `SOCK_SEQPACKET` sockets; `ep` the supervisor's epoll descriptor.
    pub fn new(
        dev_listener: RawFd,
        host_listener: RawFd,
        audio_listener: RawFd,
        mic_listener: RawFd,
        ep: RawFd,
        display: Display,
        eac_rate: u32,
        log_dir: Option<&std::path::Path>,
    ) -> Result<DevHub, String> {
        // SAFETY: plain syscalls; results are checked.
        let fb = unsafe {
            let fd = libc::syscall(
                libc::SYS_memfd_create,
                FB_MEMFD_NAME.as_ptr(),
                libc::MFD_CLOEXEC,
            ) as RawFd;
            if fd < 0 {
                return Err(format!(
                    "framebuffer memfd: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let fd = OwnedFd::from_raw_fd(fd);
            if libc::ftruncate(
                fd.as_raw_fd(),
                (display.smem_len() + FB_TRAILER_LEN) as libc::off_t,
            ) != 0
            {
                return Err(format!(
                    "framebuffer size: {}",
                    std::io::Error::last_os_error()
                ));
            }
            fd
        };
        let h = DevHub {
            dev_listener,
            host_listener,
            ep,
            fb,
            conns: HashMap::new(),
            audio: crate::audio::Audio::new(audio_listener, mic_listener, eac_rate),
            display,
            log: crate::logger::Logger::new(log_dir),
        };
        h.watch(dev_listener);
        h.watch(host_listener);
        Ok(h)
    }

    fn watch(&self, fd: RawFd) {
        let mut ev = libc::epoll_event {
            events: libc::EPOLLIN as u32,
            u64: fd as u64,
        };
        // SAFETY: valid epoll descriptor and event.
        unsafe { libc::epoll_ctl(self.ep, libc::EPOLL_CTL_ADD, fd, &mut ev) };
    }

    fn accept(&mut self, listener: RawFd, host: bool) {
        loop {
            // SAFETY: accepting on our own listener.
            let c = unsafe {
                libc::accept4(
                    listener,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                )
            };
            if c < 0 {
                break;
            }
            if host {
                send_fb(c, self.fb.as_raw_fd(), &self.display);
                self.conns.insert(c, Kind::Host);
            } else {
                self.conns.insert(c, Kind::DevNew);
            }
            self.watch(c);
        }
    }

    /// Takes in what every log writer has sent so far, so that a reader
    /// opened after a write sees it, as with the kernel's logger. (A
    /// writer's packets otherwise wait for its turn in the event loop.)
    fn drain_log_writers(&mut self) {
        // Writers whose first packet has not been read yet, or that are
        // still waiting to be accepted: a process that wrote and exited
        // just before the reader opened (`log`, then `logcat -d`).
        self.accept(self.dev_listener, false);
        let fresh: Vec<RawFd> = self
            .conns
            .iter()
            .filter_map(|(&fd, k)| matches!(k, Kind::DevNew).then_some(fd))
            .collect();
        let mut head = [0u8; 32];
        for fd in fresh {
            // SAFETY: valid buffer; a peek leaves other devices' first
            // packet where it is.
            let n = unsafe {
                libc::recv(
                    fd,
                    head.as_mut_ptr().cast(),
                    head.len(),
                    libc::MSG_PEEK | libc::MSG_DONTWAIT,
                )
            };
            if n <= 0 {
                continue;
            }
            let Some(buf) = head[..n as usize]
                .strip_prefix(DEV_LOG_WRITE)
                .and_then(crate::logger::buffer_index)
            else {
                continue;
            };
            // SAFETY: as above; this takes the first packet off.
            unsafe { libc::recv(fd, head.as_mut_ptr().cast(), head.len(), libc::MSG_DONTWAIT) };
            self.start_log_writer(fd, buf);
        }
        let writers: Vec<(RawFd, usize, i32)> = self
            .conns
            .iter()
            .filter_map(|(&fd, k)| match *k {
                Kind::LogWriter { buf, pid } => Some((fd, buf, pid)),
                _ => None,
            })
            .collect();
        let mut packet = [0u8; 8192];
        for (fd, buf, pid) in writers {
            loop {
                // Never blocks: writer sockets are non-blocking.
                let (r, sender) = recv_from(fd, &mut packet);
                if r <= 0 {
                    // A closed writer is noticed by the event loop.
                    break;
                }
                self.log.write(
                    buf,
                    sender.filter(|&p| p > 0).unwrap_or(pid),
                    &packet[..r as usize],
                );
            }
        }
    }

    /// `fd` becomes a writer of log buffer `buf`.
    fn start_log_writer(&mut self, fd: RawFd, buf: usize) {
        let pid = peer_pid(fd);
        let on: libc::c_int = 1;
        // SAFETY: valid option value.
        unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PASSCRED,
                (&on as *const libc::c_int).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        self.conns.insert(fd, Kind::LogWriter { buf, pid });
    }

    fn close(&mut self, fd: RawFd) {
        self.conns.remove(&fd);
        // SAFETY: closing a descriptor the hub owns; this also removes it
        // from the epoll set.
        unsafe { libc::close(fd) };
    }

    fn forward(&mut self, events: &[HostEvent]) {
        if events.is_empty() {
            return;
        }
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: valid timespec.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
        // The fields are 32 bits wide in a 32-bit supervisor.
        #[allow(clippy::unnecessary_cast)]
        let (sec, usec) = (ts.tv_sec as i64, ts.tv_nsec as i64 / 1000);
        let mut buf = Vec::new();
        let mut dead = Vec::new();
        for (&fd, kind) in &self.conns {
            let Kind::Sink { wide } = *kind else {
                continue;
            };
            // The guest's reader takes at most 256 events per read.
            for chunk in events.chunks(MAX_EVENTS_PER_PACKET) {
                encode(chunk, wide, sec, usec, &mut buf);
                if !send_all(fd, &buf) {
                    dead.push(fd);
                    break;
                }
            }
        }
        for fd in dead {
            self.close(fd);
        }
    }

    /// True if `fd` belongs to the hub; the event has then been handled.
    pub fn on_readable(&mut self, fd: RawFd) -> bool {
        if fd == self.dev_listener {
            self.accept(fd, false);
            return true;
        }
        if fd == self.host_listener {
            self.accept(fd, true);
            return true;
        }
        if !self.conns.contains_key(&fd) {
            return false;
        }
        // A log message is up to 4 KiB.
        let mut buf = [0u8; 8192];
        let mut from_host = Vec::new();
        loop {
            let (r, sender) = recv_from(fd, &mut buf);
            if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
                break;
            }
            if r <= 0 {
                self.close(fd);
                break;
            }
            let packet = &buf[..r as usize];
            match self.conns[&fd] {
                Kind::DevNew => {
                    if packet == DEV_FB {
                        send_fb(fd, self.fb.as_raw_fd(), &self.display);
                        self.close(fd);
                        break;
                    } else if packet == DEV_EAC || packet == DEV_PCM {
                        // Sound runs on threads of its own (audio.rs).
                        self.conns.remove(&fd);
                        // SAFETY: valid epoll descriptor; null event allowed for DEL.
                        unsafe {
                            libc::epoll_ctl(self.ep, libc::EPOLL_CTL_DEL, fd, std::ptr::null_mut())
                        };
                        // SAFETY: the hub owned fd; ownership moves to the audio thread.
                        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
                        if packet == DEV_EAC {
                            self.audio.serve_guest(fd);
                        } else {
                            self.audio.serve_pcm(fd);
                        }
                        break;
                    } else if packet == DEV_INPUT64 || packet == DEV_INPUT32 {
                        let wide = packet == DEV_INPUT64;
                        self.conns.insert(fd, Kind::Sink { wide });
                    } else if let Some(name) = packet.strip_prefix(DEV_LOG_WRITE)
                        && let Some(buf) = crate::logger::buffer_index(name)
                    {
                        self.start_log_writer(fd, buf);
                    } else if let Some(name) = packet.strip_prefix(DEV_LOG_READ)
                        && let Some(buf) = crate::logger::buffer_index(name)
                    {
                        self.drain_log_writers();
                        if let Some(r) = self.log.reader(buf) {
                            send_fd(fd, &LOG_READER_MAGIC.to_le_bytes(), r.as_raw_fd());
                        }
                        self.close(fd);
                        break;
                    } else {
                        self.close(fd);
                        break;
                    }
                }
                // What the guest writes to its input device (LEDs, force
                // feedback) is dropped.
                Kind::Sink { .. } => {}
                // The writer's pid, not the opener's (a packet queued
                // before SO_PASSCRED was on has none, or pid 0).
                Kind::LogWriter { buf, pid } => {
                    self.log
                        .write(buf, sender.filter(|&p| p > 0).unwrap_or(pid), packet)
                }
                // A burst from the host goes on as one packet.
                Kind::Host => from_host.extend(decode(packet)),
            }
        }
        self.forward(&from_host);
        true
    }
}
