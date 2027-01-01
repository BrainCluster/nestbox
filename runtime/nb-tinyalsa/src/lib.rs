//! `libtinyalsa.so` for the guest's audio HAL on Android 11 to 14
//! (docs/specs/audio.md section 2.3). The emulator's HAL there
//! (`android.hardware.audio@N.0-impl.ranchu`) drives an ALSA card through
//! this library; Nestbox has none, so the HAL threw all sound away and
//! recorded a test tone. nb-run binds this file over the image's library:
//! each PCM stream is a connection to `/dev/nbpcm`, as Nestbox's own HAL
//! uses. Only what that HAL calls is here.
//!
//! The loader puts this library into a guest process, so it may need
//! nothing but libc.
#![cfg(target_os = "android")]
#![allow(clippy::missing_safety_doc)]

use core::ffi::{c_char, c_int, c_uint, c_void};
use nb_abi::devipc::pcm::{DIR_IN, DIR_OUT, IN_PACKET_MAX, MAGIC, Open};

/// `PCM_IN`, the same in both versions of tinyalsa.
const PCM_IN: c_uint = 0x1000_0000;

/// The sound on its way to the supervisor, about 45 ms: what
/// `audio.primary.nbox` uses.
static OUT_SOCKET_BUFFER: c_int = 8192;
/// A packet has to fit in that buffer.
const OUT_PACKET: usize = 2048;

/// The start of `struct pcm_config`, the same in both versions. The formats
/// after it (0 is signed 16-bit, the only one the HAL has) are not needed.
#[repr(C)]
pub struct PcmConfig {
    channels: c_uint,
    rate: c_uint,
}

pub struct Pcm {
    fd: c_int,
    out: bool,
    channels: c_uint,
    /// The rest of a packet a read did not take.
    staged: [u8; IN_PACKET_MAX],
    from: usize,
    len: usize,
}

fn connect(out: bool, config: &PcmConfig) -> c_int {
    let open = Open {
        magic: MAGIC,
        dir: if out { DIR_OUT } else { DIR_IN },
        rate: config.rate,
        channels: config.channels,
    };
    let header = open.to_bytes();
    if Open::parse(&header).is_none() {
        return -1;
    }
    // SAFETY: plain syscalls with valid arguments.
    unsafe {
        let fd = libc::open(c"/dev/nbpcm".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
        if fd < 0 {
            return -1;
        }
        if out {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&raw const OUT_SOCKET_BUFFER).cast(),
                size_of::<c_int>() as libc::socklen_t,
            );
        }
        let n = libc::send(fd, header.as_ptr().cast(), header.len(), libc::MSG_NOSIGNAL);
        if n != header.len() as isize {
            libc::close(fd);
            return -1;
        }
        fd
    }
}

/// Never null, as tinyalsa's: `pcm_is_ready` tells.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pcm_open(
    _card: c_uint,
    _device: c_uint,
    flags: c_uint,
    config: *const PcmConfig,
) -> *mut Pcm {
    let out = flags & PCM_IN == 0;
    // SAFETY: the caller's config, null or valid.
    let config = unsafe { config.as_ref() };
    let fd = config.map_or(-1, |c| connect(out, c));
    Box::into_raw(Box::new(Pcm {
        fd,
        out,
        channels: config.map_or(2, |c| c.channels.max(1)),
        staged: [0; IN_PACKET_MAX],
        from: 0,
        len: 0,
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pcm_close(pcm: *mut Pcm) -> c_int {
    if pcm.is_null() {
        return 0;
    }
    // SAFETY: from pcm_open, closed once.
    unsafe {
        let pcm = Box::from_raw(pcm);
        if pcm.fd >= 0 {
            libc::close(pcm.fd);
        }
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pcm_is_ready(pcm: *const Pcm) -> c_int {
    // SAFETY: from pcm_open.
    unsafe { pcm.as_ref() }.is_some_and(|p| p.fd >= 0) as c_int
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pcm_prepare(pcm: *mut Pcm) -> c_int {
    // SAFETY: from pcm_open.
    unsafe { pcm_is_ready(pcm) - 1 }
}

#[unsafe(no_mangle)]
pub extern "C" fn pcm_get_error(_pcm: *const Pcm) -> *const c_char {
    c"no sound stream from Nestbox".as_ptr()
}

/// Android 11's HAL turns what it wrote or read into frames with it. Every
/// stream is 16-bit.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pcm_bytes_to_frames(pcm: *const Pcm, bytes: c_uint) -> c_uint {
    // SAFETY: from pcm_open.
    bytes / (2 * unsafe { pcm.as_ref() }.map_or(2, |p| p.channels))
}

/// Blocks until the sound fits in the stream's buffer, like a sound card.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pcm_write(pcm: *mut Pcm, data: *const c_void, count: c_uint) -> c_int {
    // SAFETY: from pcm_open; `count` bytes at `data`.
    let (pcm, data) = unsafe {
        (
            &*pcm,
            core::slice::from_raw_parts(data.cast::<u8>(), count as usize),
        )
    };
    if pcm.fd < 0 || !pcm.out {
        return -libc::EINVAL;
    }
    for packet in data.chunks(OUT_PACKET) {
        loop {
            // SAFETY: a valid packet.
            let n = unsafe {
                libc::send(
                    pcm.fd,
                    packet.as_ptr().cast(),
                    packet.len(),
                    libc::MSG_NOSIGNAL,
                )
            };
            if n == packet.len() as isize {
                break;
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return -e.raw_os_error().unwrap_or(libc::EIO);
            }
        }
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pcm_read(pcm: *mut Pcm, data: *mut c_void, count: c_uint) -> c_int {
    // SAFETY: from pcm_open; `count` bytes at `data`.
    let (pcm, mut data) = unsafe {
        (
            &mut *pcm,
            core::slice::from_raw_parts_mut(data.cast::<u8>(), count as usize),
        )
    };
    if pcm.fd < 0 || pcm.out {
        return -libc::EINVAL;
    }
    while !data.is_empty() {
        if pcm.from == pcm.len {
            // SAFETY: a valid buffer.
            let n =
                unsafe { libc::recv(pcm.fd, pcm.staged.as_mut_ptr().cast(), pcm.staged.len(), 0) };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return -e.raw_os_error().unwrap_or(libc::EIO);
            }
            if n == 0 {
                return -libc::EIO;
            }
            (pcm.from, pcm.len) = (0, n as usize);
        }
        let n = data.len().min(pcm.len - pcm.from);
        let (now, rest) = data.split_at_mut(n);
        now.copy_from_slice(&pcm.staged[pcm.from..pcm.from + n]);
        pcm.from += n;
        data = rest;
    }
    0
}

/// Android 14's HAL counts in frames (tinyalsa 2); the result is how many
/// were written.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pcm_writei(pcm: *mut Pcm, data: *const c_void, frames: c_uint) -> c_int {
    // SAFETY: from pcm_open; `frames` frames of 16-bit samples at `data`.
    unsafe {
        let bytes = frames * 2 * (*pcm).channels;
        match pcm_write(pcm, data, bytes) {
            0 => frames as c_int,
            e => e,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pcm_readi(pcm: *mut Pcm, data: *mut c_void, frames: c_uint) -> c_int {
    // SAFETY: as pcm_writei.
    unsafe {
        let bytes = frames * 2 * (*pcm).channels;
        match pcm_read(pcm, data, bytes) {
            0 => frames as c_int,
            e => e,
        }
    }
}

/// The HAL gives a stream up without a mixer, so there is one, with no
/// controls: the volume is the framework's.
static MIXER: u32 = 0;

#[unsafe(no_mangle)]
pub extern "C" fn mixer_open(_card: c_uint) -> *mut c_void {
    (&raw const MIXER).cast_mut().cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn mixer_close(_mixer: *mut c_void) {}

#[unsafe(no_mangle)]
pub extern "C" fn mixer_get_ctl_by_name(_mixer: *mut c_void, _name: *const c_char) -> *mut c_void {
    core::ptr::null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn mixer_ctl_get_num_values(_ctl: *const c_void) -> c_uint {
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn mixer_ctl_get_value(_ctl: *const c_void, _id: c_uint) -> c_int {
    -libc::EINVAL
}

#[unsafe(no_mangle)]
pub extern "C" fn mixer_ctl_set_value(_ctl: *mut c_void, _id: c_uint, _value: c_int) -> c_int {
    -libc::EINVAL
}

#[unsafe(no_mangle)]
pub extern "C" fn mixer_ctl_set_percent(_ctl: *mut c_void, _id: c_uint, _percent: c_int) -> c_int {
    -libc::EINVAL
}
