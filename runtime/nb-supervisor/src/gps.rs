//! GPS (docs/specs/gps.md): a guest's `qemud:gps` pipe connection is answered
//! with NMEA 0183 sentences, as the emulator's GPS does. The guest's GNSS HAL
//! reads the pipe: `gps_qemu.c` up to Android 10 wants `$GPGGA` only, the
//! goldfish `GnssHwConn` from Android 11 on needs `$GPRMC` as well (see
//! [sentences]).
//!
//! The fix is either a simulated position from `nb-run run --gps LAT,LNG,ALT`
//! (the virtual phone's `gpsLat`, `gpsLng` and `gpsAlt` settings), or the
//! phone's own location in host mode (`--gps-host`): the app sends each new
//! location on `run/gps` ([`HostListener`]), and every sentence uses the
//! latest one. Without either no sentences are sent: the connection is held
//! open, as before.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A position: latitude and longitude in degrees (south and west negative)
/// and altitude in metres above sea level; speed in metres per second and
/// its direction in degrees from north, both 0 for one that stands still.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fix {
    pub lat: f64,
    pub lng: f64,
    pub alt: f64,
    pub speed: f64,
    pub course: f64,
}

/// Where the guest's fixes come from: a fixed simulated position, or the
/// phone's location the app sends on `run/gps` (host GPS).
#[derive(Clone, Debug)]
pub enum Source {
    Fixed(Fix),
    Host(Host),
}

/// The latest location the phone sent on `run/gps`, shared between the
/// listener in the supervisor's loop and the threads answering `qemud:gps`.
#[derive(Clone, Debug, Default)]
pub struct Host(Arc<Mutex<Option<(Fix, Instant)>>>);

/// The phone sends a fix about every second. After this long without one it
/// no longer counts as moving: a map would drive on for ever.
const MOVING_FOR: Duration = Duration::from_secs(10);

impl Host {
    pub fn new() -> Host {
        Host::default()
    }

    /// Keeps `fix` as the latest; the next sentence uses it.
    pub fn set(&self, fix: Fix) {
        if let Ok(mut g) = self.0.lock() {
            *g = Some((fix, Instant::now()));
        }
    }

    /// The latest fix, if the phone has sent one.
    pub fn get(&self) -> Option<Fix> {
        self.at(Instant::now())
    }

    fn at(&self, now: Instant) -> Option<Fix> {
        let (fix, when) = (*self.0.lock().ok()?)?;
        if now.saturating_duration_since(when) <= MOVING_FOR {
            return Some(fix);
        }
        Some(Fix { speed: 0.0, ..fix })
    }
}

/// A GPS as the supervisor gets it: where the fixes come from and the
/// guest's Android API level, which picks the sentences ([sentences]).
#[derive(Clone, Debug)]
pub struct Gps {
    pub source: Source,
    pub api: u32,
}

impl Gps {
    /// The fix to use now: the simulated one, or the phone's latest.
    pub fn fix(&self) -> Option<Fix> {
        match &self.source {
            Source::Fixed(f) => Some(*f),
            Source::Host(h) => h.get(),
        }
    }
}

/// From this Android API level on the guest's GNSS HAL needs `$GPRMC` too.
pub const BOTH_SENTENCES_FROM_API: u32 = 30;

/// The ranges the settings allow, checked again here.
const LAT_RANGE: std::ops::RangeInclusive<f64> = -90.0..=90.0;
const LNG_RANGE: std::ops::RangeInclusive<f64> = -180.0..=180.0;
const ALT_RANGE: std::ops::RangeInclusive<f64> = -1000.0..=20_000.0;

impl Fix {
    /// `LAT,LNG,ALT`, as `nb-run --gps` takes it: three finite numbers in
    /// range, separated by commas. `None` otherwise.
    pub fn parse(s: &str) -> Option<Fix> {
        let mut it = s.split(',');
        let lat: f64 = it.next()?.trim().parse().ok()?;
        let lng: f64 = it.next()?.trim().parse().ok()?;
        let alt: f64 = it.next()?.trim().parse().ok()?;
        if it.next().is_some() {
            return None;
        }
        if !(lat.is_finite() && LAT_RANGE.contains(&lat))
            || !(lng.is_finite() && LNG_RANGE.contains(&lng))
            || !(alt.is_finite() && ALT_RANGE.contains(&alt))
        {
            return None;
        }
        Some(Fix {
            lat,
            lng,
            alt,
            ..Fix::default()
        })
    }
}

/// UTC time and date, as the sentences carry them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Utc {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub day: u8,
    pub month: u8,
    pub year: u16,
}

impl Utc {
    /// `hhmmss`, six digits (`%06d` in the HALs' parser: no decimals).
    fn time(&self) -> String {
        format!("{:02}{:02}{:02}", self.hour, self.minute, self.second)
    }

    /// `ddmmyy`, six digits.
    fn date(&self) -> String {
        format!("{:02}{:02}{:02}", self.day, self.month, self.year % 100)
    }

    /// The current UTC time on the phone.
    #[cfg(unix)]
    fn now() -> Utc {
        // SAFETY: gmtime_r fills a caller-provided struct; time is a plain
        // syscall. The result is checked before it is read.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let t = unsafe { libc::time(std::ptr::null_mut()) };
        let ok = unsafe { libc::gmtime_r(&t, &mut tm) };
        if ok.is_null() {
            return Utc {
                hour: 0,
                minute: 0,
                second: 0,
                day: 1,
                month: 1,
                year: 1970,
            };
        }
        Utc {
            hour: tm.tm_hour as u8,
            minute: tm.tm_min as u8,
            second: tm.tm_sec as u8,
            day: tm.tm_mday as u8,
            month: (tm.tm_mon + 1) as u8,
            year: (tm.tm_year + 1900) as u16,
        }
    }
}

/// XOR of the bytes between `$` and `*`, the NMEA checksum.
fn checksum(body: &str) -> u8 {
    body.bytes().fold(0, |a, b| a ^ b)
}

/// `$<body>*XX\r\n` with the checksum of `body`.
fn sentence(body: &str) -> String {
    format!("${body}*{:02X}\r\n", checksum(body))
}

/// Degrees and minutes as NMEA writes them: `dddmm.mmmm` (longitude) or
/// `ddmm.mmmm` (latitude). `width` is the number of degree digits (3 or 2).
fn ddmm(degrees: f64, width: usize) -> String {
    let a = degrees.abs();
    let d = a.trunc() as u32;
    let m = (a - d as f64) * 60.0;
    format!("{:0width$}{:07.4}", d, m, width = width)
}

/// The NMEA sentences for one reading, each ending in CR LF: `$GPGGA`
/// (time, position, fix quality, satellites, HDOP, altitude) and, from
/// Android 11 on, `$GPRMC` (time, validity, position, speed, course, date,
/// variation).
///
/// The guest's HAL decides which sentences make sense. Up to Android 10
/// (API 29) `gps_qemu.c` reports a fix for every sentence it parses: with
/// both sentences apps get two fixes a second, the `$GPRMC` one without an
/// altitude. From Android 11 (API 30) `gnss_hw_listener.cpp` needs
/// `$GPRMC`: a `$GPGGA` alone gives no fix. So `api` picks: `$GPGGA` only
/// below API 30, both from API 30 on.
///
/// The goldfish HALs are strict about two fields (found on Android 13, and
/// the same parser rules are in Android 11 and 12): the time is six digits
/// without a decimal point (`%06d` followed by `,`), and `$GPRMC` carries
/// the magnetic variation (`0.0,W`) so its `sscanf` gets all thirteen fields.
pub fn sentences(fix: &Fix, utc: Utc, api: u32) -> String {
    let ns = if fix.lat >= 0.0 { 'N' } else { 'S' };
    let ew = if fix.lng >= 0.0 { 'E' } else { 'W' };
    let lat = ddmm(fix.lat, 2);
    let lng = ddmm(fix.lng, 3);
    let time = utc.time();
    let date = utc.date();
    // The goldfish HALs ignore HDOP, and report a fixed accuracy of their
    // own (20 m on Android 9 and 10, 5 m on Android 11 and later).
    let gga = format!(
        "GPGGA,{time},{lat},{ns},{lng},{ew},1,08,0.9,{:.1},M,0.0,M,,",
        fix.alt
    );
    let rmc = format!(
        "GPRMC,{time},A,{lat},{ns},{lng},{ew},{:.1},{:.1},{date},0.0,W",
        fix.speed / KNOT,
        fix.course
    );
    let mut out = String::new();
    out.push_str(&sentence(&gga));
    if api >= BOTH_SENTENCES_FROM_API {
        out.push_str(&sentence(&rmc));
    }
    out
}

/// Metres per second in a knot, as the goldfish HAL reckons.
const KNOT: f64 = 0.514444;

/// How often the sentences are sent: once a second, as the emulator does.
#[cfg(unix)]
const PERIOD: std::time::Duration = std::time::Duration::from_secs(1);

/// Sends the sentences for the current fix on `fd` (a duplicate of the
/// guest's `qemud:gps` connection) once a second until the guest closes it.
/// In host mode the phone's latest fix is used each time; before the phone
/// has sent one nothing is sent, but a closed peer is noticed: the guest
/// sends nothing on this pipe, so a readable end means end of file. Runs on
/// a thread of its own; the connection is closed when the thread ends.
#[cfg(unix)]
pub fn stream(fd: std::os::fd::RawFd, gps: Gps) {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    // SAFETY: the caller passes a descriptor it owns (a dup of the socket).
    let sock = unsafe { OwnedFd::from_raw_fd(fd) };
    let _ = std::thread::Builder::new()
        .name("nb-gps".into())
        .spawn(move || {
            loop {
                if let Some(fix) = gps.fix() {
                    let text = sentences(&fix, Utc::now(), gps.api);
                    let mut off = 0;
                    while off < text.len() {
                        // SAFETY: valid buffer of the remaining bytes; our own socket.
                        let r = unsafe {
                            libc::send(
                                sock.as_raw_fd(),
                                text.as_ptr().add(off).cast(),
                                text.len() - off,
                                libc::MSG_NOSIGNAL,
                            )
                        };
                        if r > 0 {
                            off += r as usize;
                            continue;
                        }
                        let e = std::io::Error::last_os_error();
                        if e.kind() == std::io::ErrorKind::WouldBlock {
                            // The guest is not reading right now; try again shortly.
                            std::thread::sleep(std::time::Duration::from_millis(100));
                            continue;
                        }
                        // The guest went away (EPIPE, ECONNRESET) or another error:
                        // stop; dropping `sock` closes our copy.
                        return;
                    }
                } else if peer_closed(sock.as_raw_fd()) {
                    return;
                }
                std::thread::sleep(PERIOD);
            }
        });
}

/// Whether the guest has closed its end of the qemud:gps socket. Without a
/// fix the thread never writes, so this is how it notices and lets go of the
/// descriptor instead of sleeping for ever. The guest sends nothing here:
/// data waiting (peeked, not consumed) or WouldBlock means it is still there.
#[cfg(unix)]
fn peer_closed(fd: std::os::fd::RawFd) -> bool {
    let mut byte = 0u8;
    // SAFETY: valid one-byte buffer and a socket descriptor we own.
    let r = unsafe {
        libc::recv(
            fd,
            (&mut byte as *mut u8).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    if r == 0 {
        return true;
    }
    if r > 0 {
        return false;
    }
    let e = std::io::Error::last_os_error();
    !matches!(
        e.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
    )
}

/// The app's connection to `run/gps` for host GPS ([`nb_abi::devipc::GPS_SOCK`]):
/// each packet is a [`nb_abi::devipc::gps::Fix`] and replaces the latest
/// position in [`Host`]. Lives in the supervisor's epoll loop, like the
/// motion sensors. One connection at a time; a new one replaces the old.
#[cfg(unix)]
pub struct HostListener {
    listener: std::os::fd::RawFd,
    ep: std::os::fd::RawFd,
    app: std::os::fd::RawFd,
    host: Host,
}

#[cfg(unix)]
impl HostListener {
    /// `listener`: the listening, non-blocking `SOCK_SEQPACKET` socket at
    /// `run/gps`; `ep`: the loop's epoll descriptor; `host`: where the fixes
    /// go.
    pub fn new(listener: std::os::fd::RawFd, ep: std::os::fd::RawFd, host: Host) -> HostListener {
        let l = HostListener {
            listener,
            ep,
            app: -1,
            host,
        };
        l.watch(listener);
        l
    }

    fn watch(&self, fd: std::os::fd::RawFd) {
        let mut ev = libc::epoll_event {
            events: libc::EPOLLIN as u32,
            u64: fd as u64,
        };
        // SAFETY: valid epoll descriptor and event.
        unsafe { libc::epoll_ctl(self.ep, libc::EPOLL_CTL_ADD, fd, &mut ev) };
    }

    /// True if `fd` belongs to the host GPS; the event has then been handled.
    pub fn on_readable(&mut self, fd: std::os::fd::RawFd) -> bool {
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
                    // SAFETY: closing our old connection.
                    unsafe { libc::close(self.app) };
                }
                self.app = c;
                self.watch(c);
            }
            return true;
        }
        if fd == self.app && fd >= 0 {
            let mut buf = [0u8; 256];
            loop {
                // SAFETY: valid buffer; our own connection.
                let r = unsafe {
                    libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT)
                };
                if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock
                {
                    break;
                }
                if r <= 0 {
                    // SAFETY: closing our own connection.
                    unsafe { libc::close(fd) };
                    self.app = -1;
                    break;
                }
                if let Some(f) = nb_abi::devipc::gps::Fix::parse(&buf[..r as usize]) {
                    self.host.set(Fix {
                        lat: f.lat,
                        lng: f.lng,
                        alt: f.alt,
                        speed: f.speed,
                        course: f.course,
                    });
                }
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTC: Utc = Utc {
        hour: 12,
        minute: 34,
        second: 56,
        day: 27,
        month: 12,
        year: 2026,
    };
    const BEIJING: Fix = Fix {
        lat: 39.9042,
        lng: 116.4074,
        alt: 43.5,
        speed: 0.0,
        course: 0.0,
    };

    /// The NMEA checksum, written out again for the tests (independent of
    /// `checksum`).
    fn cs(body: &str) -> u8 {
        body.bytes().fold(0u8, |a, b| a ^ b)
    }

    #[test]
    fn checksum_of_a_known_sentence() {
        // The classic example from the NMEA documentation: *47.
        let body = "GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,";
        assert_eq!(checksum(body), 0x47);
        assert_eq!(sentence(body), format!("${body}*47\r\n"));
    }

    #[test]
    fn beijing_fix_sentences() {
        let s = sentences(&BEIJING, UTC, 33);
        let lines: Vec<&str> = s.split("\r\n").filter(|l| !l.is_empty()).collect();
        assert_eq!(lines.len(), 2);
        // $GPGGA,hhmmss,ddmm.mmmm,N,dddmm.mmmm,E,quality,satellites,hdop,alt,M,...
        assert_eq!(
            lines[0],
            "$GPGGA,123456,3954.2520,N,11624.4440,E,1,08,0.9,43.5,M,0.0,M,,*4C"
        );
        // $GPRMC,hhmmss,A,lat,N,lon,E,speed,course,ddmmyy,variation,W
        assert_eq!(
            lines[1],
            "$GPRMC,123456,A,3954.2520,N,11624.4440,E,0.0,0.0,271226,0.0,W*6B"
        );
        assert!(s.ends_with("\r\n"));
    }

    #[test]
    fn old_hal_gets_only_gga() {
        // gps_qemu.c (Android 10 and older) reports a fix for every sentence:
        // $GPRMC would be a second one, without altitude.
        let s = sentences(&BEIJING, UTC, 29);
        assert_eq!(s.lines().count(), 1, "{s}");
        assert!(
            s.starts_with("$GPGGA,123456,3954.2520,N,11624.4440,E,1,08,0.9,43.5,M,0.0,M,,*4C"),
            "{s}"
        );
        assert!(!s.contains("GPRMC"), "{s}");
    }

    #[test]
    fn new_hal_gets_both_sentences() {
        // gnss_hw_listener.cpp (Android 11 and later) needs $GPRMC too.
        let s = sentences(&BEIJING, UTC, 30);
        assert_eq!(s.lines().count(), 2, "{s}");
        assert!(s.contains("$GPRMC,"), "{s}");
    }

    #[test]
    fn checksums_match_the_fields() {
        let s = sentences(&BEIJING, UTC, 33);
        for line in s.lines() {
            let line = line.trim_end_matches('\r');
            let (body, given) = line[1..].split_once('*').expect("checksum marker");
            assert_eq!(given, format!("{:02X}", cs(body)));
        }
    }

    #[test]
    fn south_and_west_are_negative() {
        // The southern and western hemispheres: 33.8688 S, 151.2093 W.
        let s = sentences(
            &Fix {
                lat: -33.8688,
                lng: -151.2093,
                alt: 58.0,
                ..Fix::default()
            },
            UTC,
            33,
        );
        assert!(
            s.contains("$GPGGA,123456,3352.1280,S,15112.5580,W,1,08,"),
            "{s}"
        );
        assert!(
            s.contains("$GPRMC,123456,A,3352.1280,S,15112.5580,W,0.0,0.0,271226,0.0,W*"),
            "{s}"
        );
    }

    #[test]
    fn single_digit_degrees_keep_their_zeros() {
        // 5.08539 degrees: 5 degrees, 5.1234 minutes. The latitude's degrees
        // take two digits and the longitude's three.
        let lat = 5.0 + 5.1234 / 60.0;
        let s = sentences(
            &Fix {
                lat,
                lng: lat,
                alt: 0.0,
                ..Fix::default()
            },
            UTC,
            33,
        );
        assert!(s.contains(",0505.1234,N,00505.1234,E,"), "{s}");
    }

    #[test]
    fn time_and_date_have_no_decimals() {
        let s = sentences(
            &BEIJING,
            Utc {
                hour: 0,
                minute: 0,
                second: 5,
                day: 3,
                month: 1,
                year: 2025,
            },
            33,
        );
        // `%06d` then `,` in the goldfish HAL: leading zeros, no point.
        assert!(s.contains("$GPGGA,000005,"), "{s}");
        assert!(s.contains("$GPRMC,000005,A,"), "{s}");
        assert!(s.contains(",030125,0.0,W*"), "{s}");
    }

    #[test]
    fn altitude_is_kept_in_gga() {
        for alt in [-430.5, 0.0, 43.5, 8848.0] {
            let s = sentences(
                &Fix {
                    lat: 0.0,
                    lng: 0.0,
                    alt,
                    ..Fix::default()
                },
                UTC,
                33,
            );
            assert!(s.contains(&format!(",0.9,{alt:.1},M,0.0,M,,")), "{s}");
        }
    }

    #[test]
    fn fix_parses_valid_arguments() {
        assert_eq!(Fix::parse("39.9042,116.4074,43.5"), Some(BEIJING));
        assert_eq!(
            Fix::parse("-33.8688, -151.2093, 58"),
            Some(Fix {
                lat: -33.8688,
                lng: -151.2093,
                alt: 58.0,
                ..Fix::default()
            })
        );
        // Scientific notation and whole numbers.
        assert_eq!(
            Fix::parse("1e1,1.164e2,0"),
            Some(Fix {
                lat: 10.0,
                lng: 116.4,
                alt: 0.0,
                ..Fix::default()
            })
        );
        // The extremes of each range are allowed.
        assert_eq!(
            Fix::parse("90,180,20000"),
            Some(Fix {
                lat: 90.0,
                lng: 180.0,
                alt: 20000.0,
                ..Fix::default()
            })
        );
        assert_eq!(
            Fix::parse("-90,-180,-1000"),
            Some(Fix {
                lat: -90.0,
                lng: -180.0,
                alt: -1000.0,
                ..Fix::default()
            })
        );
    }

    #[test]
    fn fix_rejects_bad_arguments() {
        for bad in [
            "",
            "39.9042",
            "39.9042,116.4074",
            "39.9042,116.4074,43.5,5",
            "a,b,c",
            "NaN,116.4,0",
            "39.9,inf,0",
            "90.0001,116.4,0",
            "-91,116.4,0",
            "39.9,180.1,0",
            "39.9,-181,0",
            "39.9,116.4,20000.1",
            "39.9,116.4,-1000.1",
        ] {
            assert_eq!(Fix::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn host_has_no_fix_until_the_phone_sends_one() {
        let h = Host::new();
        assert_eq!(h.get(), None);
        let g = Gps {
            source: Source::Host(h.clone()),
            api: 33,
        };
        assert_eq!(g.fix(), None);
        h.set(BEIJING);
        // The copy in Gps and the listener's handle share the latest fix.
        assert_eq!(h.get(), Some(BEIJING));
        assert_eq!(g.fix(), Some(BEIJING));
        let g = Gps {
            source: Source::Fixed(BEIJING),
            api: 33,
        };
        assert_eq!(g.fix(), Some(BEIJING));
    }

    #[test]
    fn a_moving_phone_has_speed_and_course() {
        let fix = Fix {
            speed: 13.9, // 50 km/h
            course: 271.5,
            ..BEIJING
        };
        let s = sentences(&fix, UTC, 33);
        assert!(s.contains(",E,27.0,271.5,271226,0.0,W*"), "{s}");
        assert!(!sentences(&fix, UTC, 29).contains("271.5"));
        // It stands still when the phone says nothing more.
        let h = Host::new();
        h.set(fix);
        let now = Instant::now();
        assert_eq!(h.at(now), Some(fix));
        let later = h.at(now + Duration::from_secs(11));
        assert_eq!(later, Some(Fix { speed: 0.0, ..fix }));
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_guest_is_seen_without_a_fix() {
        let mut sv = [-1i32; 2];
        // SAFETY: valid output array for a socket pair.
        let r = unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, sv.as_mut_ptr()) };
        assert_eq!(r, 0);
        assert!(!peer_closed(sv[0]));
        // SAFETY: our own socket ends.
        unsafe { libc::close(sv[1]) };
        assert!(peer_closed(sv[0]));
        // SAFETY: our own socket.
        unsafe { libc::close(sv[0]) };
    }
}
