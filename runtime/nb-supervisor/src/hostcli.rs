//! Command-line client of the supervisor's `host` socket, for tests and
//! for driving a guest from the PC (`nb.py guest tap`, ...). It does what
//! the app's display does: take the framebuffer, send input.

use crate::inputenc;
use nb_abi::devipc::*;
use std::ffi::CString;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

fn os_err(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

/// A `SOCK_SEQPACKET` connection to `<dir>/run/<name>`.
fn connect_to(dir: &Path, name: &[u8]) -> Result<OwnedFd, String> {
    let path = dir.join("run").join(std::ffi::OsStr::from_bytes(name));
    let cpath = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: plain syscalls with valid arguments; results are checked.
    unsafe {
        let s = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0);
        if s < 0 {
            return Err(os_err("socket"));
        }
        let sock = OwnedFd::from_raw_fd(s);
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        addr.sun_family = libc::AF_UNIX as _;
        let bytes = cpath.as_bytes_with_nul();
        if bytes.len() > addr.sun_path.len() {
            return Err("socket path too long".into());
        }
        for (d, b) in addr.sun_path.iter_mut().zip(bytes) {
            *d = *b as _;
        }
        let len =
            (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len()) as libc::socklen_t;
        if libc::connect(s, (&addr as *const libc::sockaddr_un).cast(), len) != 0 {
            return Err(format!(
                "no running guest at {} ({})",
                dir.display(),
                std::io::Error::last_os_error()
            ));
        }
        Ok(sock)
    }
}

/// Connects to `<dir>/run/host`. Returns the socket and the framebuffer.
fn connect(dir: &Path) -> Result<(OwnedFd, OwnedFd, FbInfo), String> {
    use std::os::fd::AsRawFd;
    let sock = connect_to(dir, HOST_SOCK)?;
    let s = sock.as_raw_fd();
    // SAFETY: plain syscalls with valid buffers; results are checked.
    unsafe {
        let mut info = FbInfo::default();
        let mut iov = libc::iovec {
            iov_base: (&mut info as *mut FbInfo).cast(),
            iov_len: size_of::<FbInfo>(),
        };
        let mut ctl = [0u64; 4];
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = ctl.as_mut_ptr().cast();
        msg.msg_controllen = size_of_val(&ctl) as _;
        let n = libc::recvmsg(s, &mut msg, libc::MSG_CMSG_CLOEXEC);
        let c = libc::CMSG_FIRSTHDR(&msg);
        if n != size_of::<FbInfo>() as isize || info.magic != FB_INFO_MAGIC || c.is_null() {
            return Err("unexpected greeting from the supervisor".into());
        }
        let fb: RawFd = libc::CMSG_DATA(c).cast::<i32>().read_unaligned();
        Ok((sock, OwnedFd::from_raw_fd(fb), info))
    }
}

fn send(sock: &OwnedFd, events: &[HostEvent]) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let p = inputenc::to_packet(events);
    // SAFETY: valid buffer.
    let r = unsafe {
        libc::send(
            sock.as_raw_fd(),
            p.as_ptr().cast(),
            p.len(),
            libc::MSG_NOSIGNAL,
        )
    };
    if r < 0 {
        return Err(os_err("send"));
    }
    Ok(())
}

fn trailer(fb: &OwnedFd, info: &FbInfo) -> FbTrailer {
    use std::os::fd::AsRawFd;
    let mut t = FbTrailer::default();
    // SAFETY: valid buffer of the trailer's size.
    unsafe {
        libc::pread(
            fb.as_raw_fd(),
            (&mut t as *mut FbTrailer).cast(),
            size_of::<FbTrailer>(),
            info.smem_len as libc::off_t,
        )
    };
    t
}

fn num(args: &[String], i: usize) -> Result<i32, String> {
    args.get(i)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("argument {} must be a number", i + 1))
}

/// `nb-run input <dir> tap X Y | swipe X1 Y1 X2 Y2 [MS] | key CODE`
pub fn input(dir: &str, args: &[String]) -> Result<(), String> {
    let (sock, _fb, _) = connect(Path::new(dir))?;
    let pause = |ms: u64| std::thread::sleep(Duration::from_millis(ms));
    match args.first().map(String::as_str) {
        Some("tap") => {
            let (x, y) = (num(args, 1)?, num(args, 2)?);
            send(&sock, &inputenc::touch_down(0, 1, x, y, true))?;
            pause(60);
            send(&sock, &inputenc::touch_up(0, true))?;
        }
        Some("swipe") => {
            let (x1, y1, x2, y2) = (num(args, 1)?, num(args, 2)?, num(args, 3)?, num(args, 4)?);
            let ms = if args.len() > 5 { num(args, 5)? } else { 300 }.max(16);
            let steps = (ms / 16).max(1);
            send(&sock, &inputenc::touch_down(0, 1, x1, y1, true))?;
            for i in 1..=steps {
                pause(16);
                let x = x1 + (x2 - x1) * i / steps;
                let y = y1 + (y2 - y1) * i / steps;
                send(&sock, &inputenc::touch_move(0, x, y))?;
            }
            pause(16);
            send(&sock, &inputenc::touch_up(0, true))?;
        }
        Some("key") if args.len() >= 2 => {
            // A chord: down in order, up in reverse (`key 29 47` is Ctrl+V).
            let codes = (1..args.len())
                .map(|i| num(args, i).map(|c| c as u16))
                .collect::<Result<Vec<_>, _>>()?;
            for &c in &codes {
                send(&sock, &inputenc::key(c, true))?;
                pause(20);
            }
            pause(40);
            for &c in codes.iter().rev() {
                send(&sock, &inputenc::key(c, false))?;
                pause(20);
            }
        }
        Some("text") if args.len() == 2 => {
            for c in args[1].chars() {
                let Some((code, shift)) = nb_abi::devipc::input::key_for_char(c) else {
                    return Err(format!(
                        "no key types {c:?}; paste it instead (nb-run clip)"
                    ));
                };
                if shift {
                    send(
                        &sock,
                        &inputenc::key(nb_abi::devipc::input::KEY_LEFTSHIFT, true),
                    )?;
                }
                send(&sock, &inputenc::key(code, true))?;
                send(&sock, &inputenc::key(code, false))?;
                if shift {
                    send(
                        &sock,
                        &inputenc::key(nb_abi::devipc::input::KEY_LEFTSHIFT, false),
                    )?;
                }
                pause(15);
            }
        }
        _ => {
            return Err(
                "usage: nb-run input <dir> tap X Y | swipe X1 Y1 X2 Y2 [MS] | key CODE [CODE...] | text TEXT"
                    .into(),
            );
        }
    }
    // Let the supervisor read the last packet before the socket closes.
    pause(50);
    Ok(())
}

/// `nb-run fbinfo <dir> [SECONDS]`: prints the display mode and the flip
/// counter; with SECONDS, also the flips per second over that time.
pub fn fbinfo(dir: &str, args: &[String]) -> Result<(), String> {
    let (_sock, fb, info) = connect(Path::new(dir))?;
    let t0 = trailer(&fb, &info);
    println!(
        "mode {}x{} frames {} yoffset {}",
        info.width, info.height, t0.frames, t0.yoffset
    );
    if !args.is_empty() {
        let secs = num(args, 0)?.max(1) as u32;
        std::thread::sleep(Duration::from_secs(secs as u64));
        let t1 = trailer(&fb, &info);
        let n = t1.frames.wrapping_sub(t0.frames);
        println!(
            "flips {} in {} s = {:.1} per second",
            n,
            secs,
            n as f64 / secs as f64
        );
    }
    Ok(())
}

/// Receives one packet of up to `CLIP_MAX` bytes, waiting up to `ms`
/// milliseconds (-1: forever). None on timeout.
fn recv_text(sock: &OwnedFd, ms: i32) -> Result<Option<String>, String> {
    use std::os::fd::AsRawFd;
    let mut p = libc::pollfd {
        fd: sock.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd.
    if unsafe { libc::poll(&mut p, 1, ms) } != 1 {
        return Ok(None);
    }
    let mut buf = vec![0u8; CLIP_MAX + 2];
    // SAFETY: valid buffer.
    let r = unsafe { libc::recv(sock.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
    if r < 0 {
        return Err(os_err("recv"));
    }
    if r == 0 {
        return Err("the supervisor closed the connection".into());
    }
    buf.truncate(r as usize);
    Ok(Some(String::from_utf8_lossy(&buf[1..]).into_owned()))
}

/// `nb-run clip <dir> [get | set TEXT | wait SECONDS]`: prints the
/// guest's clipboard; sets it; or waits for the guest to copy something
/// and prints that (exit status 1 if nothing came).
pub fn clip(dir: &str, args: &[String]) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let sock = connect_to(Path::new(dir), CLIP_SOCK)?;
    let current = recv_text(&sock, 2000)?.ok_or("the supervisor sent no clipboard")?;
    match args.first().map(String::as_str) {
        None | Some("get") => println!("{current}"),
        Some("set") if args.len() == 2 => {
            let mut t = vec![CLIP_TAG];
            t.extend_from_slice(args[1].as_bytes());
            // SAFETY: valid buffer.
            if unsafe {
                libc::send(
                    sock.as_raw_fd(),
                    t.as_ptr().cast(),
                    t.len(),
                    libc::MSG_NOSIGNAL,
                )
            } < 0
            {
                return Err(os_err("send"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Some("wait") if args.len() == 2 => {
            let secs = num(args, 1)?.max(1);
            match recv_text(&sock, secs * 1000)? {
                Some(t) => println!("{t}"),
                None => return Err(format!("the guest copied nothing in {secs} s")),
            }
        }
        _ => return Err("usage: nb-run clip <dir> [get | set TEXT | wait SECONDS]".into()),
    }
    Ok(())
}
