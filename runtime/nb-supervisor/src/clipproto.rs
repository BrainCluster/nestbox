//! The guest's side of clipboard sharing (card X3): the emulator's
//! `clipboard` pipe service. In the guest, system_server's
//! `HostClipboardMonitor` keeps the pipe open (Android 7.1 and later, when
//! `ro.kernel.qemu` is set). Both ways a message is a 32-bit little-endian
//! length and that many bytes of text; the guest sends its clipboard when an
//! app copies text, and takes what the host sends as its clipboard without
//! sending it back. Pure code, unit-tested on the build machine.

use nb_abi::devipc::CLIP_MAX;

/// A message to the guest.
pub fn frame(text: &[u8]) -> Vec<u8> {
    let text = limit(text);
    let mut out = Vec::with_capacity(4 + text.len());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text);
    out
}

/// `text` cut to at most `CLIP_MAX` bytes, at a UTF-8 character boundary,
/// without NULs at the end (the emulator's own host side sends one).
pub fn limit(text: &[u8]) -> &[u8] {
    let mut t = text;
    while let [rest @ .., 0] = t {
        t = rest;
    }
    if t.len() <= CLIP_MAX {
        return t;
    }
    let mut end = CLIP_MAX;
    // Continuation bytes are 0b10xx_xxxx.
    while end > 0 && t[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    &t[..end]
}

/// Splits what the guest writes into messages.
#[derive(Default)]
pub struct Deframer {
    buf: Vec<u8>,
}

/// The guest announced a message too long to accept; the connection is
/// out of step and should be closed.
#[derive(Debug, PartialEq)]
pub struct TooLong(pub usize);

/// What the guest may send at most: longer text than the host ever accepts
/// is dropped, but must still be read.
const GUEST_MAX: usize = 16 << 20;

impl Deframer {
    /// Adds `data` and returns the messages it completes, each cut to
    /// `CLIP_MAX` bytes.
    pub fn push(&mut self, data: &[u8]) -> Result<Vec<Vec<u8>>, TooLong> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        while let Some(head) = self.buf.first_chunk::<4>() {
            let len = u32::from_le_bytes(*head) as usize;
            if len > GUEST_MAX {
                return Err(TooLong(len));
            }
            if self.buf.len() < 4 + len {
                break;
            }
            out.push(limit(&self.buf[4..4 + len]).to_vec());
            self.buf.drain(..4 + len);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames() {
        assert_eq!(frame(b"hi"), [2, 0, 0, 0, b'h', b'i']);
        assert_eq!(frame(b"hi\0"), [2, 0, 0, 0, b'h', b'i']);
        assert_eq!(frame(b""), [0, 0, 0, 0]);
    }

    #[test]
    fn messages_split_anywhere() {
        let mut wire = frame("héllo".as_bytes());
        wire.extend(frame(b""));
        wire.extend(frame(b"x"));
        for cut in 0..wire.len() {
            let mut d = Deframer::default();
            let mut got = d.push(&wire[..cut]).unwrap();
            got.extend(d.push(&wire[cut..]).unwrap());
            assert_eq!(got, [b"h\xc3\xa9llo".to_vec(), Vec::new(), b"x".to_vec()]);
        }
    }

    #[test]
    fn long_text_is_cut_at_a_character() {
        let mut t = vec![b'a'; CLIP_MAX - 1];
        t.extend_from_slice("é".as_bytes()); // 2 bytes across the limit
        assert_eq!(limit(&t).len(), CLIP_MAX - 1);
        let mut d = Deframer::default();
        let got = d.push(&frame_raw(&t)).unwrap();
        assert_eq!(got[0].len(), CLIP_MAX - 1);
        assert_eq!(d.push(&[0xff, 0xff, 0xff, 0x7f]), Err(TooLong(0x7fff_ffff)));
    }

    fn frame_raw(t: &[u8]) -> Vec<u8> {
        let mut out = (t.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(t);
        out
    }
}
