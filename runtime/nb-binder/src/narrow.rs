//! Binder protocol version 7 (card E4): the 32-bit structures of Android 4.4
//! and older, where pointers and sizes are 32 bits wide. Spec:
//! docs/specs/binder-wire.md, addendum E4.
//!
//! The driver works in protocol 8. With [`crate::Binder::narrow`] set, a
//! write buffer is widened to protocol 8 before the driver reads it and
//! what the driver writes for the reader is narrowed again. Transaction
//! payloads are not converted: sender and receiver are both 32-bit, so the
//! driver reads their offsets (`u32` each) and objects (16 bytes:
//! `u32 type, u32 flags, u32 binder or handle, u32 cookie`) as they are.

/// `struct flat_binder_object` in protocol 7.
pub const OBJ_SIZE: usize = 16;
/// `struct binder_transaction_data` in protocol 7.
pub const TR_SIZE: usize = 40;

const SIZE_MASK: u32 = 0x3fff << 16;

/// The argument sizes of the commands a process writes (`BC_*`, type
/// `'c'`), by number: protocol 7, protocol 8. `None`: not in protocol 7.
fn bc_sizes(nr: u32) -> Option<(usize, usize)> {
    Some(match nr {
        0 | 1 => (TR_SIZE, 64),       // TRANSACTION, REPLY
        2 => (4, 4),                  // ACQUIRE_RESULT
        3 => (4, 8),                  // FREE_BUFFER
        4..=7 => (4, 4),              // INCREFS, ACQUIRE, RELEASE, DECREFS
        8 | 9 => (8, 16),             // INCREFS_DONE, ACQUIRE_DONE
        10 => (8, 8),                 // ATTEMPT_ACQUIRE
        11..=13 => (0, 0),            // REGISTER, ENTER, EXIT_LOOPER
        14 | 15 => (8, 12),           // REQUEST, CLEAR_DEATH_NOTIFICATION
        16 => (4, 8),                 // DEAD_BINDER_DONE
        _ => return None,
    })
}

/// The same for what the driver writes (`BR_*`, type `'r'`).
fn br_sizes(nr: u32) -> Option<(usize, usize)> {
    Some(match nr {
        0 | 4 => (4, 4),              // ERROR, ACQUIRE_RESULT
        1 | 5 | 6 | 12 | 13 | 14 | 17 => (0, 0),
        2 | 3 => (TR_SIZE, 64),       // TRANSACTION, REPLY
        7..=10 => (8, 16),            // INCREFS .. DECREFS
        11 => (12, 24),               // ATTEMPT_ACQUIRE
        15 | 16 => (4, 8),            // DEAD_BINDER, CLEAR_DEATH_NOTIFICATION_DONE
        _ => return None,
    })
}

fn with_size(cmd: u32, size: usize) -> u32 {
    (cmd & !SIZE_MASK) | ((size as u32) << 16)
}

fn u32at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// A protocol 7 write buffer in protocol 8, and the positions of its
/// commands in both: `(wide, narrow)` at the start of each command and at
/// the end. A command that is cut short or unknown is copied as it is, for
/// the driver to refuse.
pub fn widen(w: &[u8]) -> (Vec<u8>, Vec<(usize, usize)>) {
    let mut out = Vec::with_capacity(w.len() * 2);
    let mut marks = vec![(0, 0)];
    let mut pos = 0;
    while pos + 4 <= w.len() {
        let cmd = u32at(w, pos);
        let nsz = ((cmd >> 16) & 0x3fff) as usize;
        let sizes = ((cmd >> 8) & 0xff == b'c' as u32)
            .then(|| bc_sizes(cmd & 0xff))
            .flatten()
            .filter(|&(n, _)| n == nsz);
        let Some((_, wsz)) = sizes else { break };
        if pos + 4 + nsz > w.len() {
            break;
        }
        let a = &w[pos + 4..pos + 4 + nsz];
        out.extend_from_slice(&with_size(cmd, wsz).to_le_bytes());
        match cmd & 0xff {
            0 | 1 => {
                // target, cookie: pointer-sized; code, flags, pid, euid;
                // data_size, offsets_size, buffer, offsets: pointer-sized.
                let x = |i: usize| u32at(a, i) as u64;
                out.extend_from_slice(&x(0).to_le_bytes());
                out.extend_from_slice(&x(4).to_le_bytes());
                out.extend_from_slice(&a[8..24]);
                for i in [24, 28, 32, 36] {
                    out.extend_from_slice(&x(i).to_le_bytes());
                }
            }
            3 | 16 | 8 | 9 => {
                for i in (0..nsz).step_by(4) {
                    out.extend_from_slice(&(u32at(a, i) as u64).to_le_bytes());
                }
            }
            14 | 15 => {
                // u32 handle, then the cookie (a pointer).
                out.extend_from_slice(&a[0..4]);
                out.extend_from_slice(&(u32at(a, 4) as u64).to_le_bytes());
            }
            _ => out.extend_from_slice(a),
        }
        pos += 4 + nsz;
        marks.push((out.len(), pos));
    }
    out.extend_from_slice(&w[pos..]);
    (out, marks)
}

/// How much of the protocol 7 buffer the driver's `used` bytes of the
/// widened one are: commands are consumed whole.
pub fn consumed(marks: &[(usize, usize)], used: usize) -> usize {
    marks
        .iter()
        .rev()
        .find(|&&(w, _)| w <= used)
        .map_or(0, |&(_, n)| n)
}

/// What the driver wrote for a reader, in protocol 7.
pub fn narrow(r: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(r.len());
    let mut pos = 0;
    while pos + 4 <= r.len() {
        let cmd = u32at(r, pos);
        let wsz = ((cmd >> 16) & 0x3fff) as usize;
        let Some((nsz, _)) = br_sizes(cmd & 0xff).filter(|&(_, w)| w == wsz) else {
            // The driver writes nothing else.
            debug_assert!(false, "unknown read command {cmd:#x}");
            break;
        };
        if pos + 4 + wsz > r.len() {
            break;
        }
        let a = &r[pos + 4..pos + 4 + wsz];
        out.extend_from_slice(&with_size(cmd, nsz).to_le_bytes());
        match cmd & 0xff {
            2 | 3 => {
                let x = |i: usize| u64at(a, i) as u32;
                out.extend_from_slice(&x(0).to_le_bytes());
                out.extend_from_slice(&x(8).to_le_bytes());
                out.extend_from_slice(&a[16..32]);
                for i in [32, 40, 48, 56] {
                    out.extend_from_slice(&x(i).to_le_bytes());
                }
            }
            7..=10 | 15 | 16 => {
                for i in (0..wsz).step_by(8) {
                    out.extend_from_slice(&(u64at(a, i) as u32).to_le_bytes());
                }
            }
            11 => {
                out.extend_from_slice(&a[0..4]);
                out.extend_from_slice(&(u64at(a, 8) as u32).to_le_bytes());
                out.extend_from_slice(&(u64at(a, 16) as u32).to_le_bytes());
            }
            _ => out.extend_from_slice(a),
        }
        pos += 4 + wsz;
    }
    out
}
