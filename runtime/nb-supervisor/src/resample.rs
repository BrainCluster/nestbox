//! 16-bit PCM to the app player's format, 48 kHz stereo (docs/specs/audio.md
//! section 2.3).
//!
//! Guest output in another format used to be consumed in silence. Android
//! 5's emulator HAL plays at 44.1 kHz on `/dev/eac`, and Nestbox's own HAL
//! may open streams at other rates. Linear interpolation: cheap, and good
//! enough for a phone speaker; mono is copied to both channels.

/// Converts a stream of interleaved signed 16-bit little-endian frames.
pub struct Resampler {
    from: u32,
    to: u32,
    channels: usize,
    /// Position of the next output frame, in units of 1/`to` of an input
    /// frame, counted from `last`.
    pos: u64,
    /// The previous chunk's last frame (stereo), if any.
    last: Option<[i16; 2]>,
    /// Bytes of an incomplete frame left over from the previous chunk.
    rest: Vec<u8>,
}

impl Resampler {
    /// None if `channels` or `from` is not supported (1 or 2 channels,
    /// 4 to 192 kHz).
    pub fn new(from: u32, channels: usize, to: u32) -> Option<Resampler> {
        if !(1..=2).contains(&channels) || !(4000..=192_000).contains(&from) || to == 0 {
            return None;
        }
        Some(Resampler {
            from,
            to,
            channels,
            pos: 0,
            last: None,
            rest: Vec::new(),
        })
    }

    /// Appends `input`'s sound, converted, to `out` (stereo at `to`).
    pub fn process(&mut self, input: &[u8], out: &mut Vec<u8>) {
        let frame_bytes = 2 * self.channels;
        let mut data = std::mem::take(&mut self.rest);
        data.extend_from_slice(input);
        let whole = data.len() / frame_bytes * frame_bytes;
        self.rest = data[whole..].to_vec();
        let mut frames: Vec<[i16; 2]> = Vec::with_capacity(whole / frame_bytes + 1);
        frames.extend(self.last);
        for f in data[..whole].chunks_exact(frame_bytes) {
            let l = i16::from_le_bytes([f[0], f[1]]);
            let r = if self.channels == 2 {
                i16::from_le_bytes([f[2], f[3]])
            } else {
                l
            };
            frames.push([l, r]);
        }
        if frames.len() < 2 {
            self.last = frames.last().copied();
            return;
        }
        let (from, to) = (self.from as u64, self.to as u64);
        let end = (frames.len() as u64 - 1) * to;
        while self.pos < end {
            let i = (self.pos / to) as usize;
            let frac = (self.pos % to) as i64;
            for c in 0..2 {
                let a = frames[i][c] as i64;
                let b = frames[i + 1][c] as i64;
                let v = a + (b - a) * frac / to as i64;
                out.extend_from_slice(&(v as i16).to_le_bytes());
            }
            self.pos += from;
        }
        self.pos -= end;
        self.last = frames.last().copied();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo(frames: &[(i16, i16)]) -> Vec<u8> {
        frames
            .iter()
            .flat_map(|&(l, r)| [l.to_le_bytes(), r.to_le_bytes()].concat())
            .collect()
    }

    fn frames_of(b: &[u8]) -> Vec<(i16, i16)> {
        b.as_chunks::<4>()
            .0
            .iter()
            .map(|f| {
                (
                    i16::from_le_bytes([f[0], f[1]]),
                    i16::from_le_bytes([f[2], f[3]]),
                )
            })
            .collect()
    }

    #[test]
    fn keeps_the_duration() {
        // One second at 44.1 kHz, fed in odd-sized pieces, is one second
        // at 48 kHz (give or take the frame kept back for interpolation).
        let mut r = Resampler::new(44_100, 2, 48_000).unwrap();
        let input = stereo(&vec![(100, -100); 44_100]);
        let mut out = Vec::new();
        for piece in input.chunks(1234) {
            r.process(piece, &mut out);
        }
        let n = out.len() / 4;
        assert!((47_990..=48_000).contains(&n), "{n} frames");
        assert!(frames_of(&out).iter().all(|&f| f == (100, -100)));
    }

    #[test]
    fn interpolates_between_frames() {
        // Doubling the rate puts the midpoint between two frames.
        let mut r = Resampler::new(24_000, 2, 48_000).unwrap();
        let mut out = Vec::new();
        r.process(&stereo(&[(0, 0), (1000, -1000), (2000, -2000)]), &mut out);
        assert_eq!(
            frames_of(&out),
            vec![(0, 0), (500, -500), (1000, -1000), (1500, -1500)]
        );
    }

    #[test]
    fn mono_goes_to_both_channels() {
        let mut r = Resampler::new(48_000, 1, 48_000).unwrap();
        let mut out = Vec::new();
        let input: Vec<u8> = [7i16, 8, 9].iter().flat_map(|s| s.to_le_bytes()).collect();
        r.process(&input, &mut out);
        assert_eq!(frames_of(&out), vec![(7, 7), (8, 8)]);
    }

    #[test]
    fn refuses_what_it_cannot_convert() {
        assert!(Resampler::new(44_100, 6, 48_000).is_none());
        assert!(Resampler::new(100, 2, 48_000).is_none());
    }
}
