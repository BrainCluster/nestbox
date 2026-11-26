//! Display and input plumbing between the shim, the supervisor and the host
//! app. Spec: docs/specs/display-input.md.

/// Guest display mode. Fixed until the container configuration carries one.
pub const FB_WIDTH: u32 = 720;
pub const FB_HEIGHT: u32 = 1280;
/// Screens in the framebuffer memfd (front and back).
pub const FB_BUFFERS: u32 = 2;
/// Bytes of pixel memory: `FB_BUFFERS` screens of RGBX, a multiple of 4096.
pub const FB_SMEM_LEN: u32 = FB_WIDTH * FB_HEIGHT * 4 * FB_BUFFERS;
/// One page follows the pixels. It starts with [`FbTrailer`].
pub const FB_TRAILER_LEN: u32 = 4096;
/// Name of the memfd; the shim recognises framebuffer descriptors by it.
pub const FB_MEMFD_NAME: &core::ffi::CStr = c"nb-fb0";

/// What the guest writes at offset `FB_SMEM_LEN` on every page flip.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FbTrailer {
    /// Line at which the front screen starts: 0 or `FB_HEIGHT`.
    pub yoffset: u32,
    /// Number of flips so far (wraps).
    pub frames: u32,
}

/// Socket in the container's `run` directory for emulated devices
/// (`SOCK_SEQPACKET`). The shim's first packet is the device name.
pub const DEV_SOCK: &[u8] = b"dev";
/// First packet: asks for the framebuffer. Answer: [`FbInfo`] with the
/// memfd as `SCM_RIGHTS`; then the supervisor closes the connection.
pub const DEV_FB: &[u8] = b"fb0";
/// First packet: this connection is the guest's end of the input device of
/// a 64-bit process (24-byte `struct input_event`).
pub const DEV_INPUT64: &[u8] = b"input0:64";
/// The same for a 32-bit process (16-byte `struct input_event`).
pub const DEV_INPUT32: &[u8] = b"input0:32";

/// First packet: this connection is the guest's `/dev/eac`, the emulator's
/// sound device (docs/specs/audio.md).
pub const DEV_EAC: &[u8] = b"eac";

/// Socket in the container's `run` directory for the app's audio player
/// (`SOCK_SEQPACKET`): the supervisor sends the guest's sound as packets of
/// raw PCM in the format of [`audio`].
pub const AUDIO_SOCK: &[u8] = b"audio";

/// The sound format of the guest's audio HAL (`audio.primary.goldfish_legacy`).
pub mod audio {
    /// Output: 48 kHz, stereo, signed 16-bit little-endian. The HAL takes
    /// whatever rate the guest's mixer asks for, and the mixer picks the
    /// highest rate in the image's audio_policy.conf: 48000 (measured: a
    /// 440 Hz tone played at 44.1 kHz came out at 403 Hz).
    pub const OUT_RATE: u32 = 48000;
    pub const OUT_CHANNELS: usize = 2;
    /// Input: 8 kHz, mono, signed 16-bit little-endian.
    pub const IN_RATE: u32 = 8000;
    /// Bytes of input per packet: 20 ms.
    pub const IN_CHUNK: usize = 320;
    /// How far output may run ahead of real time when nothing plays it,
    /// like a sound card's FIFO.
    pub const OUT_LEAD_US: u64 = 50_000;
    /// Bytes of output the guest's socket may hold before `write` blocks
    /// (about 43 ms).
    pub const OUT_SOCKET_BUFFER: usize = 8192;

    /// How long `bytes` of output take to play, in microseconds.
    pub const fn out_duration_us(bytes: usize) -> u64 {
        (bytes / (OUT_CHANNELS * 2)) as u64 * 1_000_000 / OUT_RATE as u64
    }

    /// How long `bytes` of input last, in microseconds.
    pub const fn in_duration_us(bytes: usize) -> u64 {
        (bytes / 2) as u64 * 1_000_000 / IN_RATE as u64
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn durations() {
            // 48000 frames of 16-bit stereo are one second.
            assert_eq!(super::out_duration_us(48000 * 4), 1_000_000);
            assert_eq!(super::out_duration_us(4096), 21_333);
            assert_eq!(super::in_duration_us(super::IN_CHUNK), 20_000);
        }
    }
}

/// Socket in the container's `run` directory for the host app
/// (`SOCK_SEQPACKET`). On connect the supervisor sends [`FbInfo`] with the
/// framebuffer memfd as `SCM_RIGHTS`. Every packet from the app is a
/// sequence of [`HostEvent`]s, which the supervisor timestamps and hands to
/// every guest reader of the input device.
pub const HOST_SOCK: &[u8] = b"host";

pub const FB_INFO_MAGIC: u32 = 0x3142_464e; // "NFB1"

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FbInfo {
    pub magic: u32,
    pub width: u32,
    pub height: u32,
    /// Offset of [`FbTrailer`] in the memfd.
    pub smem_len: u32,
}

/// One Linux input event without its timestamp.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct HostEvent {
    pub ty: u16,
    pub code: u16,
    pub value: i32,
}

/// Identity and capabilities of the virtual input device: one multitouch
/// screen with a few keys.
pub mod input {
    pub const NAME: &[u8] = b"nestbox-input";
    pub const MAX_SLOTS: i32 = 10;

    pub const EV_SYN: u16 = 0;
    pub const EV_KEY: u16 = 1;
    pub const EV_ABS: u16 = 3;

    pub const BTN_TOUCH: u16 = 0x14a;
    /// Keys the device reports (Linux key codes; `Generic.kl` maps them).
    pub const KEYS: &[u16] = &[
        114, // KEY_VOLUMEDOWN
        115, // KEY_VOLUMEUP
        116, // KEY_POWER
        139, // KEY_MENU
        158, // KEY_BACK
        172, // KEY_HOMEPAGE -> HOME
        580, // KEY_APPSELECT -> APP_SWITCH
        BTN_TOUCH,
    ];

    pub const ABS_MT_SLOT: u16 = 0x2f;
    pub const ABS_MT_TOUCH_MAJOR: u16 = 0x30;
    pub const ABS_MT_POSITION_X: u16 = 0x35;
    pub const ABS_MT_POSITION_Y: u16 = 0x36;
    pub const ABS_MT_TRACKING_ID: u16 = 0x39;
    pub const ABS_MT_PRESSURE: u16 = 0x3a;

    /// `(axis, maximum)`; every minimum is 0.
    pub const AXES: &[(u16, i32)] = &[
        (ABS_MT_SLOT, MAX_SLOTS - 1),
        (ABS_MT_TOUCH_MAJOR, 255),
        (ABS_MT_POSITION_X, super::FB_WIDTH as i32 - 1),
        (ABS_MT_POSITION_Y, super::FB_HEIGHT as i32 - 1),
        (ABS_MT_TRACKING_ID, 65535),
        (ABS_MT_PRESSURE, 255),
    ];
}
