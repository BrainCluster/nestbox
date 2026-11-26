//! Display and input plumbing between the shim, the supervisor and the host
//! app. Spec: docs/specs/display-input.md.

/// Screens in the framebuffer memfd (front and back).
pub const FB_BUFFERS: u32 = 2;
/// One page follows the pixels. It starts with [`FbTrailer`].
pub const FB_TRAILER_LEN: u32 = 4096;

/// The guest's display mode (card K8): chosen per container
/// (`container.json` `display`), given to `nb-run run --display`, and held
/// in every process's `ProcState`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Display {
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub _pad: u32,
}

impl Display {
    /// The mode before card K8, and what a container without one gets.
    pub const DEFAULT: Display = Display {
        width: 720,
        height: 1280,
        dpi: 320,
        _pad: 0,
    };
    pub const MIN_SIDE: u32 = 320;
    pub const MAX_SIDE: u32 = 4096;
    pub const MIN_DPI: u32 = 120;
    pub const MAX_DPI: u32 = 640;

    pub const fn new(width: u32, height: u32, dpi: u32) -> Display {
        Display {
            width,
            height,
            dpi,
            _pad: 0,
        }
    }

    pub const fn is_valid(&self) -> bool {
        self.width >= Self::MIN_SIDE
            && self.width <= Self::MAX_SIDE
            && self.height >= Self::MIN_SIDE
            && self.height <= Self::MAX_SIDE
            && self.width % 2 == 0
            && self.height % 2 == 0
            && self.dpi >= Self::MIN_DPI
            && self.dpi <= Self::MAX_DPI
    }

    /// This mode if it is valid, else [`Display::DEFAULT`] (a zeroed state).
    pub const fn or_default(self) -> Display {
        if self.is_valid() { self } else { Self::DEFAULT }
    }

    /// Bytes of pixel memory: [`FB_BUFFERS`] screens of RGBX, rounded up to
    /// a whole page. The [`FbTrailer`] page starts here.
    pub const fn smem_len(&self) -> u32 {
        (self.width * self.height * 4 * FB_BUFFERS).div_ceil(4096) * 4096
    }

    /// Parses `WxH@DPI`, e.g. `1080x1920@420`. None if malformed or out of
    /// range.
    pub fn parse(s: &str) -> Option<Display> {
        let (size, dpi) = s.split_once('@')?;
        let (w, h) = size.split_once('x')?;
        let d = Display::new(w.parse().ok()?, h.parse().ok()?, dpi.parse().ok()?);
        d.is_valid().then_some(d)
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    #[test]
    fn parse_and_sizes() {
        assert_eq!(Display::parse("720x1280@320"), Some(Display::DEFAULT));
        assert_eq!(
            Display::parse("1080x1920@420"),
            Some(Display::new(1080, 1920, 420))
        );
        for bad in ["", "1080x1920", "1080@420", "x1920@420", "1081x1920@420", "100x200@320", "720x1280@700", "720x1280@-1"] {
            assert_eq!(Display::parse(bad), None, "{bad}");
        }
        assert_eq!(Display::DEFAULT.smem_len(), 720 * 1280 * 8);
        // Rounded up to a page.
        assert_eq!(Display::new(1080, 2340, 440).smem_len() % 4096, 0);
        assert!(Display::new(1082, 2338, 440).smem_len() >= 1082 * 2338 * 8);
        let zero = Display::new(0, 0, 0);
        assert_eq!(zero.or_default(), Display::DEFAULT);
    }
}
/// Name of the memfd; the shim recognises framebuffer descriptors by it.
pub const FB_MEMFD_NAME: &core::ffi::CStr = c"nb-fb0";

/// What the guest writes at offset [`Display::smem_len`] on every page flip.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FbTrailer {
    /// Line at which the front screen starts: 0 or the display's height.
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

/// Socket in the container's `run` directory for clipboard sharing
/// (`SOCK_SEQPACKET`, docs/specs/clipboard-keyboard.md). Every packet, both
/// ways, is [`CLIP_TAG`] and then the whole clipboard as UTF-8 text (the tag
/// keeps an empty clipboard apart from end of file). On connect the supervisor
/// sends the guest's current text (no text if it has none); then
/// one packet each time the guest's clipboard changes. A packet from a
/// client becomes the guest's clipboard and goes to the other clients.
pub const CLIP_SOCK: &[u8] = b"clip";
/// First byte of every packet on [`CLIP_SOCK`].
pub const CLIP_TAG: u8 = b'c';
/// Longest clipboard text passed either way, in bytes; longer text is cut
/// at a character boundary.
pub const CLIP_MAX: usize = 128 * 1024;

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
/// screen with a full keyboard.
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
    /// The keyboard (card X3), as inclusive ranges of Linux key codes that
    /// `Generic.kl` and `Generic.kcm` map to a full PC keyboard: Escape to
    /// F12 (letters, digits, punctuation, modifiers, keypad), right Ctrl and
    /// Alt, the navigation block, the Meta keys. Having letter keys makes
    /// the guest see a hardware keyboard; its on-screen keyboard still shows
    /// because the image sets `show_ime_with_hard_keyboard`.
    pub const KEYBOARD: &[(u16, u16)] = &[(1, 88), (96, 111), (125, 126)];
    /// Linux key codes the guest's text uses.
    pub const KEY_LEFTSHIFT: u16 = 42;
    pub const KEY_LEFTCTRL: u16 = 29;

    /// The Linux key and whether Shift is needed to type `c` on a US
    /// keyboard (the guest's `Generic.kcm`), or None.
    pub const fn key_for_char(c: char) -> Option<(u16, bool)> {
        const LETTERS: [u16; 26] = [
            30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47,
            17, 45, 21, 44,
        ];
        const DIGITS: [u16; 10] = [11, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        Some(match c {
            'a'..='z' => (LETTERS[c as usize - 'a' as usize], false),
            'A'..='Z' => (LETTERS[c as usize - 'A' as usize], true),
            '0'..='9' => (DIGITS[c as usize - '0' as usize], false),
            ' ' => (57, false),
            '\n' => (28, false),
            '\t' => (15, false),
            '-' => (12, false),
            '_' => (12, true),
            '=' => (13, false),
            '+' => (13, true),
            '[' => (26, false),
            '{' => (26, true),
            ']' => (27, false),
            '}' => (27, true),
            ';' => (39, false),
            ':' => (39, true),
            '\'' => (40, false),
            '"' => (40, true),
            '`' => (41, false),
            '~' => (41, true),
            '\\' => (43, false),
            '|' => (43, true),
            ',' => (51, false),
            '<' => (51, true),
            '.' => (52, false),
            '>' => (52, true),
            '/' => (53, false),
            '?' => (53, true),
            '!' => (2, true),
            '@' => (3, true),
            '#' => (4, true),
            '$' => (5, true),
            '%' => (6, true),
            '^' => (7, true),
            '&' => (8, true),
            '*' => (9, true),
            '(' => (10, true),
            ')' => (11, true),
            _ => return None,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn us_keyboard() {
            assert_eq!(key_for_char('q'), Some((16, false)));
            assert_eq!(key_for_char('M'), Some((50, true)));
            assert_eq!(key_for_char('0'), Some((11, false)));
            assert_eq!(key_for_char('@'), Some((3, true)));
            assert_eq!(key_for_char('?'), Some((53, true)));
            assert_eq!(key_for_char('é'), None);
            // Every printable ASCII character has a key on the keyboard.
            for c in ' '..='~' {
                let (k, _) = key_for_char(c).unwrap();
                assert!(KEYBOARD.iter().any(|&(a, b)| (a..=b).contains(&k)), "{c}");
            }
        }
    }

    pub const ABS_MT_SLOT: u16 = 0x2f;
    pub const ABS_MT_TOUCH_MAJOR: u16 = 0x30;
    pub const ABS_MT_POSITION_X: u16 = 0x35;
    pub const ABS_MT_POSITION_Y: u16 = 0x36;
    pub const ABS_MT_TRACKING_ID: u16 = 0x39;
    pub const ABS_MT_PRESSURE: u16 = 0x3a;

    /// The axes the device reports; every minimum is 0.
    pub const AXES: &[u16] = &[
        ABS_MT_SLOT,
        ABS_MT_TOUCH_MAJOR,
        ABS_MT_POSITION_X,
        ABS_MT_POSITION_Y,
        ABS_MT_TRACKING_ID,
        ABS_MT_PRESSURE,
    ];

    /// An axis's maximum on a screen of mode `d`, or None if the device
    /// has no such axis. Positions are guest pixels.
    pub const fn axis_max(axis: u16, d: &super::Display) -> Option<i32> {
        Some(match axis {
            ABS_MT_SLOT => MAX_SLOTS - 1,
            ABS_MT_TOUCH_MAJOR | ABS_MT_PRESSURE => 255,
            ABS_MT_POSITION_X => d.width as i32 - 1,
            ABS_MT_POSITION_Y => d.height as i32 - 1,
            ABS_MT_TRACKING_ID => 65535,
            _ => return None,
        })
    }
}
