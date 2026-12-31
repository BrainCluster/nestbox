//! Motion sensors (card D5, docs/specs/sensors.md): the guest's
//! `qemud:sensors` pipe connections on one side, spoken to as the emulator
//! does; the app's `run/sensors` connection on the other, which delivers
//! the phone's accelerometer, gyroscope and magnetometer while the guest
//! has them enabled. Runs in the supervisor's epoll loop; owned by the pipe
//! hub, which hands over each guest connection once it has named the
//! service.
//!
//! Guest commands (each a qemud frame: four hex digits of length, then the
//! text): `list-sensors`, answered with a decimal mask of the sensors in
//! the boot's [`Layout`], or `list-sensors:gyro` (Nestbox's HAL), answered
//! in [`Layout::Gyro`]'s; `set:<name>:<0|1>`; `set-delay:<ms>`. Events: `<name>:<x>:<y>:<z>` for
//! each reading, then `guest-sync:<ns>` (the reading's time on the guest's
//! clock, which Android 9's HAL and Nestbox's use as the timestamp) and
//! `sync:<us>` (the older HALs: the same time in microseconds; they keep
//! the offset to their clock at the first one).

use nb_abi::devipc::sensors::{self as abi, Sample, Subscribe};
use std::collections::HashMap;
use std::os::fd::RawFd;

/// Bits of the mask the guest's HAL reads from `list-sensors`: each HAL
/// numbers its sensors itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// The emulator's HAL up to Android 7.1: acceleration 0, magnetic
    /// field 1; no gyroscope.
    Old,
    /// Android 8 and later, and Nestbox's own HAL (which asks
    /// `list-sensors:gyro`, as it runs on ROMs whose emulator HAL would be
    /// [`Layout::Old`]): acceleration 0, gyroscope 1, magnetic field 2, the
    /// same as [`abi`]'s kinds.
    Gyro,
}

impl Layout {
    /// The bit for a sensor kind, if this HAL has the sensor.
    fn bit(self, kind: u32) -> Option<u32> {
        match (self, kind) {
            (_, abi::ACCEL) => Some(0),
            (Layout::Old, abi::MAG) => Some(1),
            (Layout::Gyro, abi::GYRO) => Some(1),
            (Layout::Gyro, abi::MAG) => Some(2),
            _ => None,
        }
    }

    /// The `list-sensors` answer for the sensors in `kinds`.
    pub fn mask(self, kinds: u32) -> u32 {
        (0..abi::KINDS)
            .filter(|k| kinds & (1 << k) != 0)
            .filter_map(|k| self.bit(k))
            .fold(0, |m, b| m | 1 << b)
    }
}

/// The name a HAL uses in `set:` for a sensor kind.
fn kind_of(name: &str) -> Option<u32> {
    match name {
        "acceleration" => Some(abi::ACCEL),
        "gyroscope" => Some(abi::GYRO),
        "magnetic-field" => Some(abi::MAG),
        _ => None,
    }
}

/// The name of a kind's readings in events.
fn event_name(kind: u32) -> &'static str {
    match kind {
        abi::ACCEL => "acceleration",
        abi::GYRO => "gyroscope",
        _ => "magnetic",
    }
}

/// `text` as a qemud frame.
pub fn frame(text: &str) -> Vec<u8> {
    let mut f = format!("{:04x}", text.len()).into_bytes();
    f.extend_from_slice(text.as_bytes());
    f
}

/// The frames for one reading.
pub fn event(s: &Sample) -> Vec<u8> {
    let mut out = frame(&format!(
        "{}:{}:{}:{}",
        event_name(s.kind),
        s.v[0],
        s.v[1],
        s.v[2]
    ));
    out.extend(frame(&format!("guest-sync:{}", s.time_ns)));
    out.extend(frame(&format!("sync:{}", s.time_ns / 1000)));
    out
}

/// What a phone lying still with its screen up reads, now.
#[allow(clippy::unnecessary_cast)] // 32-bit libc's timespec
fn resting(kind: u32) -> Sample {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid output pointer.
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut t) };
    Sample {
        kind,
        v: match kind {
            abi::ACCEL => [0.0, 0.0, 9.81],
            abi::GYRO => [0.0; 3],
            _ => [0.0, 20.0, -40.0],
        },
        time_ns: t.tv_sec as i64 * 1_000_000_000 + t.tv_nsec as i64,
    }
}

/// Splits a guest's byte stream into qemud frames.
#[derive(Default)]
pub struct Deframer {
    buf: Vec<u8>,
}

impl Deframer {
    /// The whole frames so far; `None` if the stream is not qemud frames.
    pub fn push(&mut self, data: &[u8]) -> Option<Vec<String>> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            if self.buf.len() < 4 {
                break;
            }
            let len = std::str::from_utf8(&self.buf[..4])
                .ok()
                .and_then(|h| usize::from_str_radix(h, 16).ok())?;
            if self.buf.len() < 4 + len {
                break;
            }
            out.push(String::from_utf8_lossy(&self.buf[4..4 + len]).into_owned());
            self.buf.drain(..4 + len);
        }
        Some(out)
    }
}

/// The most a guest connection may have waiting to be sent; readings that
/// would go beyond are dropped whole (a HAL that does not read gets none).
const MAX_PENDING: usize = 4096;
/// The period before the guest asks for one (the emulator's HALs ask right
/// after enabling a sensor).
const DEFAULT_PERIOD_US: u32 = 200_000;

struct Guest {
    deframer: Deframer,
    /// Kinds enabled on this connection.
    enabled: u32,
    period_us: u32,
    /// Bytes not yet sent, whole frames.
    pending: Vec<u8>,
}

pub struct Sensors {
    listener: RawFd,
    ep: RawFd,
    /// The app's connection; a new one replaces the old.
    app: RawFd,
    guests: HashMap<RawFd, Guest>,
    /// The phone's sensors, [`abi`] kinds.
    available: u32,
    /// How a plain `list-sensors` is answered.
    layout: Layout,
    /// What the app was last asked for.
    asked: Subscribe,
    /// Answer the enabling of a sensor with a reading at once
    /// ([`resting`]); the app sends its own only while it shows the guest.
    pub first_reading: bool,
    pub trace: bool,
}

fn close(fd: RawFd) {
    // SAFETY: closing a descriptor the caller owns; this also removes it
    // from the epoll set.
    unsafe { libc::close(fd) };
}

/// Sends what it can of `buf` to the non-blocking stream `fd` and removes
/// it from `buf`. False if the connection is gone.
fn flush(fd: RawFd, buf: &mut Vec<u8>) -> bool {
    while !buf.is_empty() {
        // SAFETY: valid buffer.
        let r = unsafe {
            libc::send(
                fd,
                buf.as_ptr().cast(),
                buf.len(),
                libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
            )
        };
        if r > 0 {
            buf.drain(..r as usize);
            continue;
        }
        return r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock;
    }
    true
}

impl Sensors {
    /// `listener`: the listening, non-blocking `SOCK_SEQPACKET` socket at
    /// `run/sensors`, or -1; `available`: the phone's sensors as [`abi`]
    /// kinds (none without the app); `ep`: the loop's epoll descriptor.
    pub fn new(listener: RawFd, available: u32, layout: Layout, ep: RawFd) -> Sensors {
        let s = Sensors {
            listener,
            ep,
            app: -1,
            guests: HashMap::new(),
            available: available & abi::ALL,
            layout,
            asked: Subscribe::default(),
            first_reading: false,
            trace: false,
        };
        if listener >= 0 {
            s.watch(listener);
        }
        s
    }

    fn watch(&self, fd: RawFd) {
        let mut ev = libc::epoll_event {
            events: libc::EPOLLIN as u32,
            u64: fd as u64,
        };
        // SAFETY: valid epoll descriptor and event.
        unsafe { libc::epoll_ctl(self.ep, libc::EPOLL_CTL_ADD, fd, &mut ev) };
    }

    /// Takes over a guest's `qemud:sensors` connection, already watched by
    /// the loop.
    pub fn attach_guest(&mut self, fd: RawFd) {
        self.guests.insert(
            fd,
            Guest {
                deframer: Deframer::default(),
                enabled: 0,
                period_us: DEFAULT_PERIOD_US,
                pending: Vec::new(),
            },
        );
    }

    fn drop_guest(&mut self, fd: RawFd) {
        if self.guests.remove(&fd).is_some() {
            close(fd);
            self.update();
        }
    }

    /// What the guest needs now: the union of the enabled sensors, at the
    /// fastest rate any connection asked for.
    fn wanted(&self) -> Subscribe {
        let mut want = Subscribe::default();
        for g in self.guests.values().filter(|g| g.enabled != 0) {
            want.mask |= g.enabled;
            want.period_us = if want.period_us == 0 {
                g.period_us
            } else {
                want.period_us.min(g.period_us)
            };
        }
        want.mask &= self.available;
        if want.mask == 0 {
            want.period_us = 0;
        }
        want
    }

    /// Tells the app when what the guest needs has changed.
    fn update(&mut self) {
        let want = self.wanted();
        if want == self.asked {
            return;
        }
        self.asked = want;
        if self.trace {
            eprintln!(
                "nb-run: guest sensors {:#x} every {} us",
                want.mask, want.period_us
            );
        }
        self.send_app(want);
    }

    fn send_app(&mut self, s: Subscribe) {
        if self.app < 0 {
            return;
        }
        let b = s.to_bytes();
        // SAFETY: valid buffer; a full socket drops the packet, and the
        // app's socket is never full (it only reads these).
        let r = unsafe {
            libc::send(
                self.app,
                b.as_ptr().cast(),
                b.len(),
                libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
            )
        };
        if r < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock {
            close(self.app);
            self.app = -1;
        }
    }

    /// A command from a guest connection; returns what to send back.
    fn command(&mut self, fd: RawFd, cmd: &str) -> Option<Vec<u8>> {
        if self.trace {
            eprintln!("nb-run: sensors HAL: {cmd}");
        }
        let layout = match cmd {
            "list-sensors" => Some(self.layout),
            "list-sensors:gyro" => Some(Layout::Gyro),
            _ => None,
        };
        if let Some(l) = layout {
            return Some(frame(&l.mask(self.available).to_string()));
        }
        let g = self.guests.get_mut(&fd)?;
        if let Some(rest) = cmd.strip_prefix("set:") {
            let (name, on) = rest.rsplit_once(':')?;
            let kind = kind_of(name)?;
            if on.trim() == "0" {
                g.enabled &= !(1 << kind);
            } else {
                let new = g.enabled & (1 << kind) == 0;
                g.enabled |= 1 << kind;
                if new && self.first_reading && self.available & (1 << kind) != 0 {
                    self.update();
                    return Some(event(&resting(kind)));
                }
            }
        } else {
            let ms: u32 = cmd.strip_prefix("set-delay:")?.trim().parse().ok()?;
            g.period_us = ms
                .saturating_mul(1000)
                .clamp(abi::MIN_PERIOD_US, abi::MAX_PERIOD_US);
        }
        self.update();
        None
    }

    /// A reading from the app: to every guest connection that has its
    /// sensor enabled.
    fn deliver(&mut self, s: &Sample) {
        let bit = 1 << s.kind;
        if self.available & bit == 0 {
            return;
        }
        let ev = event(s);
        let mut gone = Vec::new();
        for (&fd, g) in self.guests.iter_mut() {
            if g.enabled & bit == 0 {
                continue;
            }
            if g.pending.len() + ev.len() <= MAX_PENDING {
                g.pending.extend_from_slice(&ev);
            }
            if !flush(fd, &mut g.pending) {
                gone.push(fd);
            }
        }
        for fd in gone {
            self.drop_guest(fd);
        }
    }

    /// True if `fd` belongs to the sensors; the event has then been
    /// handled.
    pub fn on_readable(&mut self, fd: RawFd) -> bool {
        if fd == self.listener && fd >= 0 {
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
                if self.app >= 0 {
                    close(self.app);
                }
                self.app = c;
                self.watch(c);
                if self.trace {
                    eprintln!("nb-run: app sensors connected");
                }
                self.send_app(self.asked);
            }
            return true;
        }
        if fd == self.app && fd >= 0 {
            let mut buf = [0u8; Sample::LEN * 64];
            loop {
                // SAFETY: valid buffer.
                let r = unsafe {
                    libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT)
                };
                if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock
                {
                    break;
                }
                if r <= 0 {
                    close(fd);
                    self.app = -1;
                    break;
                }
                let samples: Vec<Sample> = Sample::parse_all(&buf[..r as usize]).collect();
                for s in &samples {
                    self.deliver(s);
                }
            }
            return true;
        }
        if !self.guests.contains_key(&fd) {
            return false;
        }
        let mut buf = [0u8; 1024];
        loop {
            // SAFETY: valid buffer.
            let r = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
                break;
            }
            if r <= 0 {
                self.drop_guest(fd);
                break;
            }
            let Some(g) = self.guests.get_mut(&fd) else {
                break;
            };
            let Some(cmds) = g.deframer.push(&buf[..r as usize]) else {
                eprintln!("nb-run: sensors HAL out of step; closed");
                self.drop_guest(fd);
                break;
            };
            for c in cmds {
                if let Some(answer) = self.command(fd, &c) {
                    let Some(g) = self.guests.get_mut(&fd) else {
                        break;
                    };
                    g.pending.extend_from_slice(&answer);
                    if !flush(fd, &mut g.pending) {
                        self.drop_guest(fd);
                        return true;
                    }
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        assert_eq!(Layout::Gyro.mask(abi::ALL), 0b111);
        assert_eq!(Layout::Old.mask(abi::ALL), 0b11);
        assert_eq!(Layout::Old.mask(1 << abi::MAG), 0b10);
        assert_eq!(Layout::Gyro.mask(1 << abi::MAG), 0b100);
        assert_eq!(Layout::Old.mask(1 << abi::GYRO), 0);
    }

    #[test]
    fn frames() {
        assert_eq!(frame("list-sensors"), b"000clist-sensors");
        let mut d = Deframer::default();
        assert_eq!(d.push(b"000clist-se").unwrap(), Vec::<String>::new());
        assert_eq!(
            d.push(b"nsors0012set:acceleration:1000").unwrap(),
            vec!["list-sensors", "set:acceleration:1"]
        );
        assert_eq!(d.push(b"0").unwrap(), vec![""]);
        assert!(Deframer::default().push(b"zzzz").is_none());
        let e = event(&Sample {
            kind: abi::MAG,
            v: [1.5, -2.0, 30.25],
            time_ns: 5_000_123_456,
        });
        assert_eq!(
            e,
            b"0015magnetic:1.5:-2:30.250015guest-sync:5000123456000csync:5000123".to_vec()
        );
    }

    #[test]
    fn commands_and_subscription() {
        let mut s = Sensors::new(-1, abi::ALL, Layout::Gyro, -1);
        s.attach_guest(100);
        s.attach_guest(101);
        assert_eq!(s.command(100, "list-sensors"), Some(frame("7")));
        s.command(100, "set:acceleration:1");
        s.command(100, "set-delay:20");
        assert_eq!(
            s.asked,
            Subscribe {
                mask: 1,
                period_us: 20000
            }
        );
        s.command(101, "set:gyroscope:1");
        s.command(101, "set-delay:1");
        assert_eq!(
            s.asked,
            Subscribe {
                mask: 3,
                period_us: abi::MIN_PERIOD_US
            }
        );
        s.command(101, "set:gyroscope:0");
        assert_eq!(s.asked.mask, 1);
        assert_eq!(s.asked.period_us, 20000);
        s.command(100, "set:acceleration:0");
        assert_eq!(s.asked, Subscribe::default());
        // The old HAL has no gyroscope; Nestbox's, on the same ROM, says
        // which layout it reads.
        let mut old = Sensors::new(-1, abi::ALL, Layout::Old, -1);
        old.attach_guest(5);
        assert_eq!(old.command(5, "list-sensors"), Some(frame("3")));
        assert_eq!(old.command(5, "list-sensors:gyro"), Some(frame("7")));
        let mut no_gyro = Sensors::new(-1, 1 << abi::ACCEL | 1 << abi::MAG, Layout::Old, -1);
        assert_eq!(no_gyro.command(5, "list-sensors:gyro"), Some(frame("5")));
        no_gyro.attach_guest(5);
        no_gyro.command(5, "set:gyroscope:1");
        assert_eq!(no_gyro.asked, Subscribe::default());
        // Without the app: no sensors.
        let mut none = Sensors::new(-1, 0, Layout::Gyro, -1);
        none.attach_guest(5);
        assert_eq!(none.command(5, "list-sensors"), Some(frame("0")));
    }
}
