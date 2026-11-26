//! Sound for the guest (card X1, docs/specs/audio.md).
//!
//! The guest's audio HAL (`audio.primary.goldfish_legacy`) writes PCM to
//! `/dev/eac` and reads microphone samples from it. In the emulator that
//! device's `write` blocks until the sound has been played, which is what
//! paces the guest's mixer. Here `/dev/eac` is a connection to the
//! supervisor (the shim opens it through the `dev` socket), and this module
//! plays the part of the sound card:
//!
//! - output: forwarded to the app's player on the `audio` socket when one
//!   is connected; the player's blocking writes then pace the guest. With
//!   no player, the sound is consumed at the rate it would play, so the
//!   guest behaves the same and its mixer never spins;
//! - input: silence at the microphone's rate.

use nb_abi::devipc::audio::*;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The app's player, if one is connected.
type Player = Arc<Mutex<Option<OwnedFd>>>;

pub struct Audio {
    player: Player,
}

fn send_all(fd: RawFd, data: &[u8]) -> bool {
    // SAFETY: valid buffer; a blocking socket.
    let r = unsafe { libc::send(fd, data.as_ptr().cast(), data.len(), libc::MSG_NOSIGNAL) };
    r == data.len() as isize
}

fn set_blocking(fd: RawFd) {
    // SAFETY: fcntl on a descriptor we own.
    unsafe {
        let fl = libc::fcntl(fd, libc::F_GETFL);
        libc::fcntl(fd, libc::F_SETFL, fl & !libc::O_NONBLOCK);
    }
}

impl Audio {
    /// `listener`: a listening `SOCK_SEQPACKET` socket for the app's player
    /// (`run/audio`). Accepts players on a thread of its own.
    pub fn new(listener: RawFd) -> Audio {
        let player: Player = Arc::new(Mutex::new(None));
        let slot = player.clone();
        set_blocking(listener);
        let _ = std::thread::Builder::new()
            .name("nb-audio-accept".into())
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
                        if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                        {
                            continue;
                        }
                        break;
                    }
                    // SAFETY: a new descriptor we own. A new player replaces the
                    // old one, which is closed.
                    *slot.lock().unwrap() = Some(unsafe { OwnedFd::from_raw_fd(c) });
                }
            });
        Audio { player }
    }

    /// Serves one guest `/dev/eac` connection until the guest closes it.
    pub fn serve_guest(&self, fd: OwnedFd) {
        set_blocking(fd.as_raw_fd());
        let input = match fd.try_clone() {
            Ok(f) => f,
            Err(_) => return,
        };
        let _ = std::thread::Builder::new()
            .name("nb-audio-in".into())
            .spawn(move || microphone(input));
        let player = self.player.clone();
        let _ = std::thread::Builder::new()
            .name("nb-audio-out".into())
            .spawn(move || speaker(fd, player));
    }
}

/// Output: guest PCM to the player, or consumed at playback speed.
fn speaker(guest: OwnedFd, player: Player) {
    let mut buf = vec![0u8; 64 * 1024];
    // When nobody plays, `debt` is how far ahead of real time the guest is.
    let mut clock = Instant::now();
    let mut debt = Duration::ZERO;
    loop {
        // SAFETY: valid buffer.
        let n = unsafe { libc::recv(guest.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        if n <= 0 {
            break;
        }
        let pcm = &buf[..n as usize];
        let sent = {
            let mut slot = player.lock().unwrap();
            match slot.as_ref() {
                Some(p) if send_all(p.as_raw_fd(), pcm) => true,
                Some(_) => {
                    // The player went away.
                    *slot = None;
                    false
                }
                None => false,
            }
        };
        if sent {
            clock = Instant::now();
            debt = Duration::ZERO;
            continue;
        }
        // No player: play the sound into the void, in real time.
        let now = Instant::now();
        debt = debt.saturating_sub(now - clock) + Duration::from_micros(out_duration_us(pcm.len()));
        clock = now;
        // Keep up to one buffer of lead, like a real device's FIFO.
        let lead = Duration::from_micros(OUT_LEAD_US);
        if debt > lead {
            std::thread::sleep(debt - lead);
        }
    }
}

/// Input: silence at the microphone's rate. Blocks once the guest's receive
/// buffer is full, so it costs nothing while nobody records.
fn microphone(guest: OwnedFd) {
    let chunk = vec![0u8; IN_CHUNK];
    let period = Duration::from_micros(in_duration_us(IN_CHUNK));
    loop {
        if !send_all(guest.as_raw_fd(), &chunk) {
            break;
        }
        std::thread::sleep(period);
    }
}
