//! Spike S5: what one hop between processes costs on this phone (card R5,
//! the broker round trip). Ping-pong over SOCK_SEQPACKET socket pairs:
//!
//! - direct: A -> B -> A, two wakeups per round trip;
//! - relay: A -> R -> B -> R -> A, R an epoll loop like the binder broker,
//!   four wakeups;
//!
//! each with blocking receives, and with receivers that poll without
//! blocking for up to `spin` microseconds first; and the relay with the
//! endpoints woken through an eventfd instead of by the socket.
//! Usage: spike_s5 [iterations] [spin_us]

#[cfg(not(target_os = "android"))]
fn main() {}

#[cfg(target_os = "android")]
fn main() {
    use nb_testbins::{check, fact, finish};
    use std::time::{Duration, Instant};

    let mut args = std::env::args().skip(1);
    let iters: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(20000);
    let spin_us: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(50);

    fn pair() -> (i32, i32) {
        let mut sv = [0i32; 2];
        // SAFETY: valid output array.
        let r =
            unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET, 0, sv.as_mut_ptr()) };
        assert_eq!(r, 0);
        (sv[0], sv[1])
    }

    /// Receives one message; with `spin`, polls without blocking first.
    fn recv(fd: i32, spin: Duration, buf: &mut [u8; 64], efd: i32) -> isize {
        if efd >= 0 {
            // Woken through an eventfd (no sync wake-up hint), then the
            // message is already there.
            let mut v = 0u64;
            loop {
                // SAFETY: valid buffer.
                let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), 64, libc::MSG_DONTWAIT) };
                if n >= 0 {
                    return n;
                }
                let mut pfd = libc::pollfd {
                    fd: efd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one valid pollfd; eight bytes into a u64. The
                // timeout covers the hang-up, which only the socket shows.
                unsafe {
                    if libc::poll(&mut pfd, 1, 20) > 0 {
                        libc::read(efd, (&mut v as *mut u64).cast(), 8);
                    }
                }
            }
        }
        if !spin.is_zero() {
            let t = Instant::now();
            loop {
                // SAFETY: valid buffer.
                let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), 64, libc::MSG_DONTWAIT) };
                if n >= 0 || t.elapsed() >= spin {
                    if n >= 0 {
                        return n;
                    }
                    break;
                }
                core::hint::spin_loop();
            }
        }
        // SAFETY: valid buffer.
        unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), 64, 0) }
    }

    fn send(fd: i32, buf: &[u8; 64]) {
        // SAFETY: valid buffer.
        unsafe { libc::send(fd, buf.as_ptr().cast(), 32, 0) };
    }

    /// Echoes every message back until the peer closes.
    fn echo(fd: i32, spin: Duration, efd: i32) {
        let mut b = [0u8; 64];
        while recv(fd, spin, &mut b, efd) > 0 {
            send(fd, &b);
        }
    }

    /// Forwards between `a` and `b` with epoll (and, with `spin`, a
    /// non-blocking epoll_wait loop first), like the broker.
    fn relay(a: i32, b: i32, spin: Duration, ea: i32, eb: i32) {
        // SAFETY: plain syscalls on our own descriptors.
        unsafe {
            let ep = libc::epoll_create1(0);
            for fd in [a, b] {
                let mut ev = libc::epoll_event {
                    events: libc::EPOLLIN as u32,
                    u64: fd as u64,
                };
                libc::epoll_ctl(ep, libc::EPOLL_CTL_ADD, fd, &mut ev);
            }
            let mut evs = [libc::epoll_event { events: 0, u64: 0 }; 4];
            let mut buf = [0u8; 64];
            let (mut send_ns, mut sends) = (0u64, 0u64);
            loop {
                let mut n = 0;
                if !spin.is_zero() {
                    let t = Instant::now();
                    while n == 0 && t.elapsed() < spin {
                        n = libc::epoll_wait(ep, evs.as_mut_ptr(), 4, 0);
                    }
                }
                if n == 0 {
                    n = libc::epoll_wait(ep, evs.as_mut_ptr(), 4, -1);
                }
                for e in &evs[..n.max(0) as usize] {
                    let from = e.u64 as i32;
                    let k = libc::recv(from, buf.as_mut_ptr().cast(), 64, libc::MSG_DONTWAIT);
                    if k == 0 {
                        // A hung-up endpoint may wait on its eventfd.
                        for e in [ea, eb] {
                            if e >= 0 {
                                let one = 1u64;
                                libc::write(e, (&one as *const u64).cast(), 8);
                            }
                        }
                        if sends > 0 {
                            println!(
                                "# relay send: {:.2} us average over {sends}",
                                send_ns as f64 / sends as f64 / 1000.0
                            );
                        }
                        return;
                    }
                    if k > 0 {
                        let t = Instant::now();
                        send(if from == a { b } else { a }, &buf);
                        let e = if from == a { eb } else { ea };
                        if e >= 0 {
                            let one = 1u64;
                            libc::write(e, (&one as *const u64).cast(), 8);
                        }
                        send_ns += t.elapsed().as_nanos() as u64;
                        sends += 1;
                    }
                }
            }
        }
    }

    /// Round-trip times in microseconds, sorted.
    fn run(iters: usize, spin: Duration, via_relay: bool, use_efd: bool) -> Vec<f64> {
        let (c, s) = pair();
        // SAFETY: no preconditions.
        let (ec, ee) = if use_efd {
            unsafe { (libc::eventfd(0, 0), libc::eventfd(0, 0)) }
        } else {
            (-1, -1)
        };
        let (r1, r2, peer) = if via_relay {
            let (x, y) = pair();
            (Some(s), Some(x), y)
        } else {
            (None, None, s)
        };
        let mut kids = Vec::new();
        // SAFETY: the children only echo or relay, then exit.
        unsafe {
            let pid = libc::fork();
            if pid == 0 {
                libc::close(c);
                for fd in [r1, r2].into_iter().flatten() {
                    libc::close(fd);
                }
                echo(peer, spin, ee);
                libc::_exit(0);
            }
            kids.push(pid);
            if let (Some(a), Some(b)) = (r1, r2) {
                let pid = libc::fork();
                if pid == 0 {
                    libc::close(c);
                    libc::close(peer);
                    relay(a, b, spin, ec, ee);
                    libc::_exit(0);
                }
                kids.push(pid);
                libc::close(a);
                libc::close(b);
            }
            libc::close(peer);
        }
        let mut b = [0u8; 64];
        let mut t = Vec::with_capacity(iters);
        for i in 0..iters + 200 {
            let s = Instant::now();
            send(c, &b);
            recv(c, spin, &mut b, ec);
            if i >= 200 {
                t.push(s.elapsed().as_secs_f64() * 1e6);
            }
        }
        // SAFETY: closing our end ends the children; then reap them.
        unsafe {
            libc::close(c);
            for k in kids {
                libc::waitpid(k, std::ptr::null_mut(), 0);
            }
        }
        t.sort_by(|a, b| a.partial_cmp(b).unwrap());
        t
    }

    let spin = Duration::from_micros(spin_us);
    {
        // A send nobody waits for: the cost of the call alone.
        let (x, y) = pair();
        let b = [0u8; 64];
        let mut bb = [0u8; 64];
        let (mut ns, mut n) = (0u128, 0u32);
        for _ in 0..400 {
            for _ in 0..50 {
                let t = Instant::now();
                send(x, &b);
                ns += t.elapsed().as_nanos();
                n += 1;
            }
            for _ in 0..50 {
                // SAFETY: valid buffer.
                unsafe { libc::recv(y, bb.as_mut_ptr().cast(), 64, 0) };
            }
        }
        fact(
            "bare_send_us",
            &format!("{:.2}", ns as f64 / n as f64 / 1000.0),
        );
        // SAFETY: our own descriptors.
        unsafe {
            libc::close(x);
            libc::close(y);
        }
    }
    for (name, sp, rel, efd) in [
        ("direct", Duration::ZERO, false, false),
        ("relay", Duration::ZERO, true, false),
        ("relay_eventfd", Duration::ZERO, true, true),
        ("direct_spin", spin, false, false),
        ("relay_spin", spin, true, false),
    ] {
        let t = run(iters, sp, rel, efd);
        let pct = |p: f64| t[((t.len() - 1) as f64 * p) as usize];
        fact(
            &format!("{name}_us"),
            &format!(
                "p50 {:.1} p90 {:.1} p99 {:.1} mean {:.1}",
                pct(0.5),
                pct(0.9),
                pct(0.99),
                t.iter().sum::<f64>() / t.len() as f64
            ),
        );
        check(!t.is_empty(), &format!("{name} ran"));
    }
    finish();
}
