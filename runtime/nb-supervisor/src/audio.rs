//! Sound for the guest (cards X1 and R6, docs/specs/audio.md).
//!
//! Two kinds of guest connection, both through the `dev` socket:
//!
//! - `/dev/eac`, the emulator's sound device, for the SDK images' legacy
//!   HAL: PCM out at 48 kHz stereo (44.1 kHz in Android 5), 8 kHz mono in, on one connection. In the
//!   emulator the device's `write` blocks until the sound has been played,
//!   which paces the guest's mixer;
//! - `/dev/nbpcm`, Nestbox's own HAL (`audio.primary.nbox`): one connection
//!   per stream, opened when the stream starts and closed on standby, with
//!   a header saying which way and in what format ([`pcm::Open`]).
//!
//! Output goes to the app's player on the `audio` socket when one is
//! connected; the player's blocking writes then pace the guest. With no
//! player, the sound is consumed at the rate it would play, so the guest
//! behaves the same and its mixer never spins.
//!
//! Input comes from the app's microphone on the `mic` socket when one is
//! connected (and only for Nestbox's HAL, which says when it records): the
//! supervisor asks it to start in the stream's format and forwards what it
//! sends. Otherwise, silence in real time.

use nb_abi::devipc::audio::*;
use nb_abi::devipc::pcm::{self, MicCommand, Open};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A connection from the app (player or microphone), if one is connected.
type Slot = Arc<Mutex<Option<OwnedFd>>>;

pub struct Audio {
    player: Slot,
    mic: Slot,
    /// The rate the guest's HAL plays at on `/dev/eac` (profile::Compat).
    eac_rate: u32,
}

/// The `/dev/eac` output format, which is also the one the app's player
/// takes.
const PLAYER: Open = Open {
    magic: pcm::MAGIC,
    dir: pcm::DIR_OUT,
    rate: OUT_RATE,
    channels: OUT_CHANNELS as u32,
};

/// The send buffer towards the app's player, about 43 ms of sound, as on the
/// guest's side. With the socket's default size, sound piled up here
/// whenever the guest's HAL leaves its pace to the player.
const PLAYER_QUEUE: libc::c_int = 8192;

/// How long a recording waits for the app's microphone before it fills the
/// gap with silence.
const MIC_TIMEOUT_MS: u32 = 100;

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

/// Limits what may wait in `fd`'s socket for the other side.
fn set_send_buffer(fd: RawFd, size: libc::c_int) {
    // SAFETY: valid option buffer.
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            (&size as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
}

/// `ms` 0: no timeout.
fn set_recv_timeout(fd: RawFd, ms: u32) {
    let tv = libc::timeval {
        tv_sec: (ms / 1000) as libc::time_t,
        tv_usec: (ms % 1000 * 1000) as libc::suseconds_t,
    };
    // SAFETY: valid option buffer.
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&tv as *const libc::timeval).cast(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
}

/// One packet, retried on EINTR: its length (0 at end of file) or the error.
fn recv(fd: RawFd, buf: &mut [u8]) -> Result<usize, std::io::Error> {
    loop {
        // SAFETY: valid buffer.
        let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// Accepts connections on `listener` into `slot`, on a thread of its own.
/// A new connection replaces the old one, which is closed.
/// `send_buffer`: how much this side may have on its way, if limited.
fn accept_into(listener: RawFd, slot: Slot, name: &str, send_buffer: Option<libc::c_int>) {
    set_blocking(listener);
    let _ = std::thread::Builder::new()
        .name(name.into())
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
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                // SAFETY: a new descriptor we own.
                let c = unsafe { OwnedFd::from_raw_fd(c) };
                if let Some(size) = send_buffer {
                    set_send_buffer(c.as_raw_fd(), size);
                }
                *slot.lock().unwrap() = Some(c);
            }
        });
}

impl Audio {
    /// `player`, `mic`: listening `SOCK_SEQPACKET` sockets for the app's
    /// player (`run/audio`) and microphone (`run/mic`).
    pub fn new(player: RawFd, mic: RawFd, eac_rate: u32) -> Audio {
        let a = Audio {
            player: Arc::new(Mutex::new(None)),
            mic: Arc::new(Mutex::new(None)),
            eac_rate,
        };
        accept_into(
            player,
            a.player.clone(),
            "nb-audio-accept",
            Some(PLAYER_QUEUE),
        );
        accept_into(mic, a.mic.clone(), "nb-mic-accept", None);
        a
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
            .spawn(move || eac_microphone(input));
        let player = self.player.clone();
        let fmt = Open {
            rate: self.eac_rate,
            ..PLAYER
        };
        let _ = std::thread::Builder::new()
            .name("nb-audio-out".into())
            .spawn(move || speaker(fd, player, fmt));
    }

    /// Serves one stream of Nestbox's HAL (`/dev/nbpcm`) until the guest
    /// closes it.
    pub fn serve_pcm(&self, fd: OwnedFd) {
        set_blocking(fd.as_raw_fd());
        let player = self.player.clone();
        let mic = self.mic.clone();
        let _ = std::thread::Builder::new()
            .name("nb-pcm".into())
            .spawn(move || {
                let mut hdr = [0u8; 64];
                let Ok(n) = recv(fd.as_raw_fd(), &mut hdr) else {
                    return;
                };
                match Open::parse(&hdr[..n]) {
                    Some(o) if o.dir == pcm::DIR_OUT => speaker(fd, player, o),
                    Some(o) => record(fd, mic, o),
                    None => eprintln!("nb-supervisor: bad audio stream header ({n} bytes)"),
                }
            });
    }
}

/// Output: guest PCM to the player, or consumed at playback speed. Another
/// format is converted to the player's (resample.rs); one that cannot be is
/// only consumed.
fn speaker(guest: OwnedFd, player: Slot, fmt: Open) {
    let mut buf = vec![0u8; 64 * 1024];
    // When nobody plays, `debt` is how far ahead of real time the guest is.
    let mut clock = Instant::now();
    let mut debt = Duration::ZERO;
    let native = fmt.rate == PLAYER.rate && fmt.channels == PLAYER.channels;
    let mut conv = if native {
        None
    } else {
        crate::resample::Resampler::new(fmt.rate, fmt.channels as usize, PLAYER.rate)
    };
    let playable = native || conv.is_some();
    let mut converted = Vec::new();
    while let Ok(n) = recv(guest.as_raw_fd(), &mut buf) {
        if n == 0 {
            break;
        }
        let pcm = match conv.as_mut() {
            Some(c) => {
                converted.clear();
                c.process(&buf[..n], &mut converted);
                &converted[..]
            }
            None => &buf[..n],
        };
        let sent = playable && {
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
        debt = debt.saturating_sub(now - clock) + Duration::from_micros(fmt.duration_us(n));
        clock = now;
        // Keep up to one buffer of lead, like a real device's FIFO.
        let lead = Duration::from_micros(OUT_LEAD_US);
        if debt > lead {
            std::thread::sleep(debt - lead);
        }
    }
}

/// Sends `pcm` to the guest in packets the HAL takes whole.
fn to_guest(guest: RawFd, pcm: &[u8]) -> bool {
    pcm.chunks(pcm::IN_PACKET_MAX).all(|c| send_all(guest, c))
}

/// Input for Nestbox's HAL: the app's microphone if one is connected and
/// free, otherwise silence, until the guest closes the stream.
fn record(guest: OwnedFd, mic: Slot, fmt: Open) {
    let g = guest.as_raw_fd();
    // One recording at a time has the microphone; it is put back after.
    let src = mic.lock().unwrap().take();
    let Some(m) = src else {
        silence(g, fmt);
        return;
    };
    let mfd = m.as_raw_fd();
    let mut buf = vec![0u8; 64 * 1024];
    // Whatever an earlier recording left in the socket is stale.
    // SAFETY: valid buffer.
    while unsafe { libc::recv(mfd, buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT) } > 0 {}
    let start = MicCommand::Start {
        rate: fmt.rate,
        channels: fmt.channels,
    };
    let mut app_alive = send_all(mfd, &start.to_bytes());
    set_recv_timeout(mfd, MIC_TIMEOUT_MS);
    let gap = vec![0u8; fmt.bytes_in_ms(MIC_TIMEOUT_MS)];
    let mut guest_alive = true;
    while app_alive && guest_alive {
        guest_alive = match recv(mfd, &mut buf) {
            // A whole number of frames, as the app sends them.
            Ok(n) if n > 0 => to_guest(g, &buf[..n - n % fmt.frame()]),
            // The app is late: keep the guest's clock going.
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => to_guest(g, &gap),
            _ => {
                app_alive = false;
                true
            }
        };
    }
    if app_alive && send_all(mfd, &MicCommand::Stop.to_bytes()) {
        set_recv_timeout(mfd, 0);
        let mut slot = mic.lock().unwrap();
        // Unless the app connected again meanwhile.
        if slot.is_none() {
            *slot = Some(m);
        }
    }
    if guest_alive {
        // The app went away during the recording.
        silence(g, fmt);
    }
}

/// Silence in real time, 20 ms at a time, until the guest closes. Blocks
/// once the guest's receive buffer is full, so it costs nothing while
/// nobody reads.
fn silence(guest: RawFd, fmt: Open) {
    let chunk = vec![0u8; fmt.bytes_in_ms(20).min(pcm::IN_PACKET_MAX)];
    let period = Duration::from_micros(fmt.duration_us(chunk.len()));
    while send_all(guest, &chunk) {
        std::thread::sleep(period);
    }
}

/// `/dev/eac` input: silence at the legacy HAL's 8 kHz mono. That HAL never
/// says when it records, so the app's microphone is not used.
///
/// The device is open all the time, so silence piles up while nobody
/// records, and a recording would read it faster than real time (measured:
/// 3 s at 16 kHz in 0.86 s). The smallest send buffer keeps the queue to a
/// few packets, like a sound card's FIFO.
fn eac_microphone(guest: OwnedFd) {
    // It only limits what the supervisor sends; the guest's own buffer (the
    // shim's, for output) is separate.
    set_send_buffer(guest.as_raw_fd(), 1);
    let chunk = vec![0u8; IN_CHUNK];
    let period = Duration::from_micros(in_duration_us(IN_CHUNK));
    while send_all(guest.as_raw_fd(), &chunk) {
        std::thread::sleep(period);
    }
}
