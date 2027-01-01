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
            && self.width.is_multiple_of(2)
            && self.height.is_multiple_of(2)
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
/// `/dev/log/<buffer>` of Android 4.4 and older (card E4): the name is
/// this prefix and the buffer's (`main`, `radio`, `events`, `system`). A
/// writer's connection carries one message per packet.
pub const DEV_LOG_WRITE: &[u8] = b"logw:";
/// A reader of `/dev/log/<buffer>`: the answer is [`LOG_READER_MAGIC`] with
/// the reader's descriptor attached, a socket that gives one
/// `struct logger_entry` per `read`.
pub const DEV_LOG_READ: &[u8] = b"logr:";
pub const LOG_READER_MAGIC: u32 = 0x474c_424e;
/// On a writer's connection: empty the buffer (`LOGGER_FLUSH_LOG`, what
/// `logcat -c` does). No message starts with a zero byte and this text.
pub const LOG_FLUSH: &[u8] = b"\0nb-flush";
/// Each buffer's size (`LOGGER_GET_LOG_BUF_SIZE`), the same for all four.
pub const LOG_BUF_SIZE: usize = 256 << 10;

/// Socket in the container's `run` directory for the app's audio player
/// (`SOCK_SEQPACKET`): the supervisor sends the guest's sound as packets of
/// raw PCM in the format of [`audio`].
pub const AUDIO_SOCK: &[u8] = b"audio";

/// First packet: this connection is one stream of Nestbox's own audio HAL
/// (`audio.primary.nbox`, card R6), the guest's `/dev/nbpcm`. The second
/// packet, from the guest, is a [`pcm::Open`]; then raw PCM, signed 16-bit
/// little-endian, one way: guest to supervisor for output, supervisor to
/// guest for input. The HAL opens a stream when it starts playing or
/// recording and closes it on standby.
pub const DEV_PCM: &[u8] = b"pcm";

/// Socket in the container's `run` directory for the app's microphone
/// (`SOCK_SEQPACKET`): the supervisor sends [`pcm::MicCommand`]s, the app
/// answers a start with raw PCM in the format it asked for until a stop.
pub const MIC_SOCK: &[u8] = b"mic";

/// The streams of `audio.primary.nbox` (docs/specs/audio.md section 2.2).
pub mod pcm {
    /// [`Open::magic`]: "NBPC".
    pub const MAGIC: u32 = 0x4350_424e;
    pub const DIR_OUT: u32 = 0;
    pub const DIR_IN: u32 = 1;

    /// What a stream carries, the HAL's first packet after the device name.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Open {
        pub magic: u32,
        /// [`DIR_OUT`] or [`DIR_IN`].
        pub dir: u32,
        /// Frames per second.
        pub rate: u32,
        /// 1 or 2.
        pub channels: u32,
    }

    impl Open {
        pub fn to_bytes(&self) -> [u8; 16] {
            let mut b = [0u8; 16];
            for (i, v) in [self.magic, self.dir, self.rate, self.channels]
                .iter()
                .enumerate()
            {
                b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            b
        }

        /// The header, if `b` is a valid one.
        pub fn parse(b: &[u8]) -> Option<Open> {
            if b.len() != 16 {
                return None;
            }
            let w = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
            let o = Open {
                magic: w(0),
                dir: w(1),
                rate: w(2),
                channels: w(3),
            };
            let ok = o.magic == MAGIC
                && (o.dir == DIR_OUT || o.dir == DIR_IN)
                && (MIN_RATE..=MAX_RATE).contains(&o.rate)
                && (o.channels == 1 || o.channels == 2);
            ok.then_some(o)
        }

        /// Bytes per frame.
        pub fn frame(&self) -> usize {
            self.channels as usize * 2
        }

        /// How long `bytes` of this stream last, in microseconds.
        pub fn duration_us(&self, bytes: usize) -> u64 {
            (bytes / self.frame()) as u64 * 1_000_000 / self.rate as u64
        }

        /// Bytes in `ms` milliseconds, whole frames.
        pub fn bytes_in_ms(&self, ms: u32) -> usize {
            (self.rate * ms / 1000) as usize * self.frame()
        }
    }

    pub const MIN_RATE: u32 = 8000;
    pub const MAX_RATE: u32 = 48000;

    /// The largest PCM packet the supervisor sends an input stream (whole
    /// frames in any format). The HAL reads packets whole into a buffer
    /// this size: a smaller read would drop the rest of a packet.
    pub const IN_PACKET_MAX: usize = 4096;

    /// Bytes an output stream's socket may hold before `write` blocks
    /// (about 43 ms at 48 kHz stereo), as for `/dev/eac`: the blocking
    /// write paces the guest's mixer. The HAL sets it.
    pub const OUT_SOCKET_BUFFER: usize = 8192;

    /// Supervisor to app on the microphone socket: start (`rate`, `channels`
    /// as in [`Open`]) or stop recording.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum MicCommand {
        Start { rate: u32, channels: u32 },
        Stop,
    }

    /// [`MicCommand`] on the wire: 12 bytes, `[MIC_START or MIC_STOP, rate,
    /// channels]` little-endian.
    pub const MIC_START: u32 = 1;
    pub const MIC_STOP: u32 = 0;

    impl MicCommand {
        pub fn to_bytes(self) -> [u8; 12] {
            let (c, r, ch) = match self {
                MicCommand::Start { rate, channels } => (MIC_START, rate, channels),
                MicCommand::Stop => (MIC_STOP, 0, 0),
            };
            let mut b = [0u8; 12];
            b[..4].copy_from_slice(&c.to_le_bytes());
            b[4..8].copy_from_slice(&r.to_le_bytes());
            b[8..].copy_from_slice(&ch.to_le_bytes());
            b
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn open_round_trip() {
            let o = Open {
                magic: MAGIC,
                dir: DIR_IN,
                rate: 16000,
                channels: 1,
            };
            assert_eq!(Open::parse(&o.to_bytes()), Some(o));
            assert_eq!(&o.to_bytes()[..4], b"NBPC");
            assert_eq!(o.bytes_in_ms(20), 640);
            assert_eq!(o.duration_us(640), 20_000);
            for bad in [
                Open { magic: 0, ..o },
                Open { dir: 2, ..o },
                Open { rate: 4000, ..o },
                Open { rate: 96000, ..o },
                Open { channels: 3, ..o },
            ] {
                assert_eq!(Open::parse(&bad.to_bytes()), None);
            }
            assert_eq!(Open::parse(&o.to_bytes()[..12]), None);
        }

        #[test]
        fn mic_commands() {
            let s = MicCommand::Start {
                rate: 48000,
                channels: 2,
            }
            .to_bytes();
            assert_eq!(&s[..4], &MIC_START.to_le_bytes());
            assert_eq!(&s[4..8], &48000u32.to_le_bytes());
            assert_eq!(MicCommand::Stop.to_bytes(), [0; 12]);
        }
    }
}

/// The sound format of the emulator's `/dev/eac` HAL
/// (`audio.primary.goldfish_legacy`, the SDK images).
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

/// Socket in the container's `run` directory for the app's motion sensors
/// (`SOCK_SEQPACKET`, docs/specs/sensors.md): the supervisor sends
/// [`sensors::Subscribe`] on connect and whenever the guest's needs change;
/// the app sends [`sensors::Sample`]s, one or more per packet.
pub const SENSORS_SOCK: &[u8] = b"sensors";

/// The motion sensors the guest gets from the phone (card D5).
pub mod sensors {
    /// The sensors, as bits of a mask and in [`Sample::kind`].
    pub const ACCEL: u32 = 0;
    pub const GYRO: u32 = 1;
    pub const MAG: u32 = 2;
    pub const KINDS: u32 = 3;
    pub const ALL: u32 = (1 << KINDS) - 1;

    /// The fastest rate the guest gets: 200 Hz, the most an app may ask
    /// of Android 12 and later without `HIGH_SAMPLING_RATE_SENSORS`.
    pub const MIN_PERIOD_US: u32 = 5000;
    /// The slowest: what the emulator's HALs give as `maxDelay`.
    pub const MAX_PERIOD_US: u32 = 500_000;

    /// Supervisor to app: deliver the sensors in `mask` (0: none, stop
    /// listening), at least every `period_us`.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Subscribe {
        pub mask: u32,
        pub period_us: u32,
    }

    impl Subscribe {
        pub const LEN: usize = 8;

        pub fn to_bytes(&self) -> [u8; Self::LEN] {
            let mut b = [0u8; Self::LEN];
            b[..4].copy_from_slice(&self.mask.to_le_bytes());
            b[4..].copy_from_slice(&self.period_us.to_le_bytes());
            b
        }

        pub fn parse(b: &[u8]) -> Option<Subscribe> {
            if b.len() != Self::LEN {
                return None;
            }
            let w = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
            Some(Subscribe {
                mask: w(0) & ALL,
                period_us: w(4),
            })
        }
    }

    /// App to supervisor: one reading, in Android's units and the phone's
    /// axes (m/s², rad/s, µT), at `time_ns` on `CLOCK_BOOTTIME`
    /// (`SensorEvent.timestamp`; the guest runs on the same kernel).
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Sample {
        pub kind: u32,
        pub v: [f32; 3],
        pub time_ns: i64,
    }

    impl Sample {
        pub const LEN: usize = 24;

        pub fn to_bytes(&self) -> [u8; Self::LEN] {
            let mut b = [0u8; Self::LEN];
            b[..4].copy_from_slice(&self.kind.to_le_bytes());
            for (i, v) in self.v.iter().enumerate() {
                b[4 + i * 4..8 + i * 4].copy_from_slice(&v.to_le_bytes());
            }
            b[16..].copy_from_slice(&self.time_ns.to_le_bytes());
            b
        }

        /// The samples in a packet: whole [`Sample::LEN`]-byte records
        /// with a known kind and finite values; others are skipped.
        pub fn parse_all(b: &[u8]) -> impl Iterator<Item = Sample> + '_ {
            b.as_chunks::<{ Self::LEN }>().0.iter().filter_map(|r| {
                let f = |i: usize| f32::from_le_bytes(r[i..i + 4].try_into().unwrap());
                let s = Sample {
                    kind: u32::from_le_bytes(r[..4].try_into().unwrap()),
                    v: [f(4), f(8), f(12)],
                    time_ns: i64::from_le_bytes(r[16..].try_into().unwrap()),
                };
                (s.kind < KINDS && s.v.iter().all(|v| v.is_finite())).then_some(s)
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn round_trip() {
            let s = Subscribe {
                mask: 5,
                period_us: 20000,
            };
            assert_eq!(Subscribe::parse(&s.to_bytes()), Some(s));
            assert_eq!(Subscribe::parse(&[0; 7]), None);
            let a = Sample {
                kind: GYRO,
                v: [0.5, -1.25, 9.81],
                time_ns: 123_456_789_012,
            };
            let bad = Sample { kind: 7, ..a };
            let nan = Sample {
                v: [0.0, f32::NAN, 0.0],
                ..a
            };
            // Two good records, two bad ones, a partial one.
            let mut buf = [0u8; Sample::LEN * 4 + 1];
            for (i, s) in [a, bad, nan, a].iter().enumerate() {
                buf[i * Sample::LEN..(i + 1) * Sample::LEN].copy_from_slice(&s.to_bytes());
            }
            let mut got = Sample::parse_all(&buf);
            assert_eq!(got.next(), Some(a));
            assert_eq!(got.next(), Some(a));
            assert_eq!(got.next(), None);
        }
    }
}

/// Socket in the container's `run` directory for the phone's location
/// (`SOCK_SEQPACKET`, docs/specs/gps.md, host mode): the app sends one
/// [`gps::Fix`] per packet whenever the phone gets a new location, which the
/// supervisor turns into the guest's NMEA sentences.
pub const GPS_SOCK: &[u8] = b"gps";

/// The phone's location for a guest whose GPS mode is host.
pub mod gps {
    /// Latitude and longitude in degrees (south and west negative), altitude
    /// in metres above sea level, speed in metres per second and the
    /// direction of movement in degrees from north (0 when unknown).
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Fix {
        pub lat: f64,
        pub lng: f64,
        pub alt: f64,
        pub speed: f64,
        pub course: f64,
    }

    impl Fix {
        /// A packet on [`super::GPS_SOCK`]: five little-endian `f64`.
        pub const LEN: usize = 40;

        pub fn to_bytes(&self) -> [u8; Self::LEN] {
            let mut b = [0u8; Self::LEN];
            b[..8].copy_from_slice(&self.lat.to_le_bytes());
            b[8..16].copy_from_slice(&self.lng.to_le_bytes());
            b[16..24].copy_from_slice(&self.alt.to_le_bytes());
            b[24..32].copy_from_slice(&self.speed.to_le_bytes());
            b[32..].copy_from_slice(&self.course.to_le_bytes());
            b
        }

        /// One packet of exactly [`Fix::LEN`] bytes with finite numbers a
        /// position can have; `None` otherwise.
        pub fn parse(b: &[u8]) -> Option<Fix> {
            if b.len() != Self::LEN {
                return None;
            }
            let f = |i: usize| f64::from_le_bytes(b[i..i + 8].try_into().unwrap());
            let fix = Fix {
                lat: f(0),
                lng: f(8),
                alt: f(16),
                speed: f(24),
                course: f(32),
            };
            (fix.lat.is_finite()
                && (-90.0..=90.0).contains(&fix.lat)
                && fix.lng.is_finite()
                && (-180.0..=180.0).contains(&fix.lng)
                && fix.alt.is_finite()
                && (-1000.0..=20_000.0).contains(&fix.alt)
                && (0.0..=10_000.0).contains(&fix.speed)
                && (0.0..=360.0).contains(&fix.course))
            .then_some(fix)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn round_trip() {
            let f = Fix {
                lat: -33.8688,
                lng: -151.2093,
                alt: 58.0,
                speed: 13.9,
                course: 271.5,
            };
            assert_eq!(Fix::parse(&f.to_bytes()), Some(f));
            assert_eq!(Fix::parse(&f.to_bytes()[..39]), None);
            assert_eq!(Fix::parse(&Fix { speed: -1.0, ..f }.to_bytes()), None);
            assert_eq!(
                Fix::parse(
                    &Fix {
                        course: f64::NAN,
                        ..f
                    }
                    .to_bytes()
                ),
                None
            );
            assert_eq!(Fix::parse(&Fix { lat: 91.0, ..f }.to_bytes()), None);
            assert_eq!(Fix::parse(&Fix { alt: f64::NAN, ..f }.to_bytes()), None);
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
        for bad in [
            "",
            "1080x1920",
            "1080@420",
            "x1920@420",
            "1081x1920@420",
            "100x200@320",
            "720x1280@700",
            "720x1280@-1",
        ] {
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
