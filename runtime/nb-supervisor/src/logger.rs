//! The kernel log device of Android 4.4 and older, `/dev/log/<buffer>`
//! (card E4; docs/specs/container-layout.md section 2.6).
//!
//! Before logd (Android 5), liblog wrote each message with one `writev` to
//! `/dev/log/main` (or `radio`, `events`, `system`): a priority byte, the
//! tag and the text, each ending in a NUL. The kernel's logger driver kept
//! a ring buffer per device and gave readers one `struct logger_entry` per
//! `read`. Here:
//!
//! - a writer's descriptor is a packet connection to the device socket, so
//!   each `writev` arrives as one message ([`Logger::write`]);
//! - a reader gets one end of a new socket pair, already holding the
//!   buffer's entries, so `logcat -d` finds them at once; new entries are
//!   sent to every reader as they come ([`Logger::reader`]).
//!
//! Entries use the driver's first header (version 1, 20 bytes); `logcat`
//! falls back to it when its `LOGGER_SET_VERSION` ioctl fails. The text of
//! the buffers but `events` is also appended to `log/logcat.txt` in the
//! container, for diagnostics from the PC.

use std::collections::VecDeque;
#[cfg(target_os = "android")]
use std::fs::File;
#[cfg(target_os = "android")]
use std::io::Write;
#[cfg(target_os = "android")]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(target_os = "android")]
use std::path::{Path, PathBuf};

/// The devices, in the order of their index.
pub const BUFFERS: [&str; 4] = ["main", "radio", "events", "system"];
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
/// The driver's sizes: 256 KiB for `main`, 64 KiB for the others.
const SIZES: [usize; 4] = [nb_abi::devipc::LOG_BUF_SIZE; 4];
/// `LOGGER_ENTRY_MAX_PAYLOAD`.
pub const MAX_PAYLOAD: usize = 4076;
/// `struct logger_entry` (version 1): `u16 len, u16 pad, i32 pid, i32 tid,
/// i32 sec, i32 nsec`.
pub const HEADER: usize = 20;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
/// The text log is started again past this size (the old one kept as `.1`).
const TEXT_MAX: u64 = 8 << 20;

/// A buffer's entries, oldest first, at most its size in all.
#[derive(Default)]
pub struct Ring {
    entries: VecDeque<Vec<u8>>,
    bytes: usize,
}

impl Ring {
    /// Adds an entry, dropping the oldest ones past `size` bytes.
    pub fn push(&mut self, e: Vec<u8>, size: usize) {
        self.bytes += e.len();
        self.entries.push_back(e);
        while self.bytes > size {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= old.len();
        }
    }

    /// Drops every entry (`logcat -c`).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub fn iter(&self) -> impl Iterator<Item = &Vec<u8>> {
        self.entries.iter()
    }
}

#[cfg(target_os = "android")]
struct Buffer {
    ring: Ring,
    /// The supervisor's ends of the readers' socket pairs.
    readers: Vec<OwnedFd>,
}

#[cfg(target_os = "android")]
pub struct Logger {
    bufs: Vec<Buffer>,
    text_path: Option<PathBuf>,
    text: Option<File>,
    text_len: u64,
}

/// The device's index: `main` for `/dev/log/main`.
pub fn buffer_index(name: &[u8]) -> Option<usize> {
    BUFFERS.iter().position(|b| b.as_bytes() == name)
}

/// One message as the driver stored it: the header, then what was written.
pub fn encode(pid: i32, tid: i32, sec: i32, nsec: i32, payload: &[u8]) -> Vec<u8> {
    let p = &payload[..payload.len().min(MAX_PAYLOAD)];
    let mut e = Vec::with_capacity(HEADER + p.len());
    e.extend_from_slice(&(p.len() as u16).to_le_bytes());
    e.extend_from_slice(&0u16.to_le_bytes());
    for v in [pid, tid, sec, nsec] {
        e.extend_from_slice(&v.to_le_bytes());
    }
    e.extend_from_slice(p);
    e
}

/// A text message as a line: `sec.ms pid P/tag: text`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn text_line(pid: i32, sec: i32, nsec: i32, payload: &[u8]) -> Option<String> {
    let (&prio, rest) = payload.split_first()?;
    let mut parts = rest.splitn(2, |&b| b == 0);
    let tag = String::from_utf8_lossy(parts.next()?);
    let msg = parts.next().unwrap_or(&[]);
    let msg = String::from_utf8_lossy(msg.strip_suffix(&[0]).unwrap_or(msg));
    let p = match prio {
        2 => 'V',
        3 => 'D',
        4 => 'I',
        5 => 'W',
        6 => 'E',
        7 => 'F',
        _ => '?',
    };
    Some(format!(
        "{sec}.{:03} {pid:5} {p}/{tag}: {}\n",
        nsec / 1_000_000,
        msg.trim_end_matches('\n')
    ))
}

#[cfg(target_os = "android")]
fn now() -> (i32, i32) {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts) };
    // The fields are 32 bits wide in a 32-bit supervisor.
    #[allow(clippy::unnecessary_cast)]
    (ts.tv_sec as i32, ts.tv_nsec as i32)
}

#[cfg(target_os = "android")]
impl Logger {
    /// `log_dir`: where `logcat.txt` goes; `None` for no text log. Each
    /// boot starts a new one; the previous boot's is kept as `.1`.
    pub fn new(log_dir: Option<&Path>) -> Logger {
        if let Some(d) = log_dir {
            let path = d.join("logcat.txt");
            if path.exists() {
                let _ = std::fs::rename(&path, path.with_extension("txt.1"));
            }
        }
        Logger {
            bufs: BUFFERS
                .iter()
                .map(|_| Buffer {
                    ring: Ring::default(),
                    readers: Vec::new(),
                })
                .collect(),
            text_path: log_dir.map(|d| d.join("logcat.txt")),
            text: None,
            text_len: 0,
        }
    }

    /// A message `pid` wrote to buffer `buf`, or the request to empty it.
    pub fn write(&mut self, buf: usize, pid: i32, payload: &[u8]) {
        if payload.is_empty() || buf >= self.bufs.len() {
            return;
        }
        if payload == nb_abi::devipc::LOG_FLUSH {
            self.bufs[buf].ring.clear();
            return;
        }
        let (sec, nsec) = now();
        // The writer's thread is not known: its process stands for it.
        let e = encode(pid, pid, sec, nsec, payload);
        if BUFFERS[buf] != "events"
            && let Some(line) = text_line(pid, sec, nsec, payload)
        {
            self.text(&line);
        }
        let b = &mut self.bufs[buf];
        b.readers.retain(|r| {
            // SAFETY: valid buffer; a full reader loses the entry, as a
            // slow reader of the driver lost the oldest ones.
            let n = unsafe {
                libc::send(
                    r.as_raw_fd(),
                    e.as_ptr().cast(),
                    e.len(),
                    libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                )
            };
            n >= 0 || std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock
        });
        b.ring.push(e, SIZES[buf]);
    }

    /// A new reader of buffer `buf`: the guest's end of a socket pair that
    /// already holds the buffer's entries.
    pub fn reader(&mut self, buf: usize) -> Option<OwnedFd> {
        let b = self.bufs.get_mut(buf)?;
        let mut sv = [0; 2];
        // SAFETY: valid array for the two descriptors.
        if unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
                0,
                sv.as_mut_ptr(),
            )
        } != 0
        {
            return None;
        }
        // SAFETY: both were just created and are ours.
        let (ours, theirs) = unsafe { (OwnedFd::from_raw_fd(sv[0]), OwnedFd::from_raw_fd(sv[1])) };
        // Room for the whole buffer, so the backlog is there at once. A
        // queued packet costs its kernel overhead too (about 1 KiB on the
        // phone, however short the entry), and a full 256 KiB buffer holds
        // thousands of entries: with room for the bytes only, the newest
        // ones were cut off. The kernel caps this at wmem_max (8 MiB on
        // the F3) and doubles it; only what is queued is used.
        let size: libc::c_int = 8 << 20;
        for fd in [&ours, &theirs] {
            // SAFETY: valid option buffer.
            unsafe {
                libc::setsockopt(
                    fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    (&size as *const libc::c_int).cast(),
                    4,
                );
                libc::setsockopt(
                    fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_RCVBUF,
                    (&size as *const libc::c_int).cast(),
                    4,
                );
            }
        }
        for e in b.ring.iter() {
            // SAFETY: valid buffer.
            let n = unsafe {
                libc::send(
                    ours.as_raw_fd(),
                    e.as_ptr().cast(),
                    e.len(),
                    libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                )
            };
            if n < 0 {
                break;
            }
        }
        b.readers.push(ours);
        Some(theirs)
    }

    fn text(&mut self, line: &str) {
        let Some(path) = &self.text_path else {
            return;
        };
        if self.text.is_none() || self.text_len > TEXT_MAX {
            if self.text.is_some() {
                let _ = std::fs::rename(path, path.with_extension("txt.1"));
            }
            self.text = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok();
            self.text_len = self
                .text
                .as_ref()
                .and_then(|f| f.metadata().ok())
                .map_or(0, |m| m.len());
        }
        if let Some(f) = &mut self.text
            && f.write_all(line.as_bytes()).is_ok()
        {
            self.text_len += line.len() as u64;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_have_the_version_1_header() {
        let e = encode(42, 43, 100, 5, b"Tag hello ");
        assert_eq!(e.len(), HEADER + 11);
        assert_eq!(u16::from_le_bytes([e[0], e[1]]), 11);
        assert_eq!(i32::from_le_bytes(e[4..8].try_into().unwrap()), 42);
        assert_eq!(i32::from_le_bytes(e[8..12].try_into().unwrap()), 43);
        assert_eq!(&e[HEADER..], b"Tag hello ");
        // A payload is capped at the driver's maximum.
        assert_eq!(
            encode(1, 1, 0, 0, &[b'x'; 9000]).len(),
            HEADER + MAX_PAYLOAD
        );
    }

    #[test]
    fn the_ring_keeps_the_newest() {
        let mut r = Ring::default();
        for i in 0..10u8 {
            r.push(vec![i; 100], 450);
        }
        let kept: Vec<u8> = r.iter().map(|e| e[0]).collect();
        assert_eq!(kept, vec![6, 7, 8, 9]);
    }

    #[test]
    fn buffers_by_name() {
        assert_eq!(buffer_index(b"main"), Some(0));
        assert_eq!(buffer_index(b"events"), Some(2));
        assert_eq!(buffer_index(b"kernel"), None);
    }

    #[test]
    fn text_lines() {
        assert_eq!(
            text_line(
                7,
                100,
                5_000_000,
                b"ActivityManager Start proc
 "
            )
            .unwrap(),
            "100.005     7 W/ActivityManager: Start proc
"
        );
        assert!(text_line(7, 0, 0, b"").is_none());
    }
}
