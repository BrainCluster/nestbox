//! VFP short vectors for 32-bit programs (syscalls.md section 9).
//!
//! With a length in FPSCR.LEN, one VFP instruction of an ARMv6 processor
//! works on up to eight registers. Libraries of Android 2's time multiply
//! matrices and copy memory that way (Unity 3, games that came from the
//! iPhone). 64-bit ARM processors ignore the length: the instruction does its
//! first element only, and the game crashes or draws nothing.
//!
//! When the guest maps such a library, each of these instructions becomes a
//! branch to a copy of it for every element. The rewriting here is pure logic
//! and unit-tested on the build machine; `trap.rs` applies it.

/// The most words `Vector::expand` writes: eight elements.
pub const MAX_ELEMENTS: usize = 8;

/// How far before the write to FPSCR its length is looked for, and how far
/// after it the vector code may go, in instructions.
const BEFORE: usize = 12;
const REGION: usize = 4096;

/// A length and stride that code gives FPSCR.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Setting {
    len: u32,
    stride: u32,
}

/// One instruction that works on a vector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vector {
    insn: u32,
    len: u32,
    stride: u32,
    /// The last operand is one register for all elements.
    scalar_m: bool,
}

/// `vmsr fpscr, rN`, unconditional: N.
fn fpscr_write(w: u32) -> Option<u32> {
    (w & 0xffff_0fff == 0xeee1_0a10).then_some(w >> 12 & 15)
}

/// What `orr rD, rN, #imm` sets in FPSCR; a `bic` sets nothing.
fn setting(w: u32, reg: u32) -> Option<Setting> {
    if w >> 28 != 14 || w >> 12 & 15 != reg {
        return None;
    }
    let imm = (w & 0xff).rotate_right((w >> 8 & 15) * 2);
    match w & 0x0fe0_0000 {
        0x0380_0000 => Some(Setting {
            len: (imm >> 16 & 7) + 1,
            stride: if imm >> 20 & 3 == 3 { 2 } else { 1 },
        }),
        0x03c0_0000 => Some(Setting { len: 1, stride: 1 }),
        _ => None,
    }
}

/// Calls `f` with the index of every vector instruction in the `n` words of
/// ARM code that `at` reads.
pub fn find(n: usize, at: impl Fn(usize) -> u32, mut f: impl FnMut(usize, Vector)) {
    let mut i = 0;
    while i < n {
        let reg = fpscr_write(at(i));
        i += 1;
        let Some(reg) = reg else { continue };
        let from = i.saturating_sub(BEFORE + 1);
        let Some(s) = (from..i - 1).rev().find_map(|j| setting(at(j), reg)) else {
            continue;
        };
        if s.len == 1 {
            continue;
        }
        // Until the length is taken back. Without an end nothing is changed:
        // it may not be code at all.
        let Some(end) = (i..n.min(i + REGION)).find(|&j| fpscr_write(at(j)).is_some()) else {
            continue;
        };
        for j in i..end {
            if let Some(v) = Vector::decode(at(j), s) {
                f(j, v);
            }
        }
        i = end;
    }
}

impl Vector {
    fn decode(w: u32, s: Setting) -> Option<Vector> {
        // Unconditional VFP data processing.
        if w & 0xff00_0e10 != 0xee00_0a00 {
            return None;
        }
        let op = (w >> 23 & 1) << 3 | (w >> 20 & 3) << 1 | (w >> 6 & 1);
        let immediate = op == 14;
        match op {
            // vmla, vmls, vnmls, vnmla, vmul, vnmul, vadd, vsub, vdiv
            0..=8 => {}
            14 => {}
            // vmov, vabs; vneg, vsqrt. The others (compare, convert) are
            // never vectors.
            15 if w >> 16 & 15 <= 1 => {}
            _ => return None,
        }
        let v = Vector {
            insn: w,
            len: s.len,
            stride: s.stride,
            scalar_m: false,
        };
        // A result in the first bank means one element.
        if v.in_first_bank(v.d()) || s.len * s.stride > v.bank() {
            return None;
        }
        Some(Vector {
            scalar_m: immediate || v.in_first_bank(v.m()),
            ..v
        })
    }

    fn double(self) -> bool {
        self.insn >> 8 & 1 != 0
    }

    /// Registers in a bank.
    fn bank(self) -> u32 {
        if self.double() { 4 } else { 8 }
    }

    /// d0-d3 and d16-d19, or s0-s7.
    fn in_first_bank(self, r: u32) -> bool {
        if self.double() { r & 12 == 0 } else { r < 8 }
    }

    /// A register's number from its four bits at `four` and one bit at `one`.
    fn reg(self, four: u32, one: u32) -> u32 {
        let (hi, lo) = (self.insn >> four & 15, self.insn >> one & 1);
        if self.double() {
            lo << 4 | hi
        } else {
            hi << 1 | lo
        }
    }

    fn d(self) -> u32 {
        self.reg(12, 22)
    }

    fn m(self) -> u32 {
        self.reg(0, 5)
    }

    /// `r`'s bits at `four` and `one`.
    fn put(self, r: u32, four: u32, one: u32) -> u32 {
        if self.double() {
            (r & 15) << four | (r >> 4) << one
        } else {
            (r >> 1) << four | (r & 1) << one
        }
    }

    /// The register `k` elements after `r`: a vector goes round in its bank.
    fn step(self, r: u32, k: u32) -> u32 {
        let last = self.bank() - 1;
        r & !last | (r + k * self.stride) & last
    }

    /// How many instructions `expand` gives.
    pub fn elements(self) -> usize {
        self.len as usize
    }

    /// The instruction for element `k`.
    pub fn element(self, k: usize) -> u32 {
        const D: u32 = 15 << 12 | 1 << 22;
        const N: u32 = 15 << 16 | 1 << 7;
        const M: u32 = 15 | 1 << 5;
        let k = k as u32;
        let mut w = self.insn & !D | self.put(self.step(self.d(), k), 12, 22);
        // Operations with one operand have the kind of operation there.
        let two = self.insn >> 23 & 1 == 0 || self.insn >> 20 & 3 == 0;
        if two {
            w = w & !N | self.put(self.step(self.reg(16, 7), k), 16, 7);
        }
        if !self.scalar_m {
            w = w & !M | self.put(self.step(self.m(), k), 0, 5);
        }
        w
    }
}

/// `b` from address `from` to `to`, if it reaches.
pub fn branch(from: usize, to: usize) -> Option<u32> {
    let d = (to as i64) - (from as i64) - 8;
    (-(1 << 25)..1 << 25)
        .contains(&d)
        .then_some(0xea00_0000 | (d >> 2) as u32 & 0x00ff_ffff)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec;
    use std::vec::Vec;

    const VMSR_R0: u32 = 0xeee1_0a10;
    const ORR_LEN4: u32 = 0xe380_0803; // orr r0, r0, #0x30000
    const BIC_LEN: u32 = 0xe3c0_0837; // bic r0, r0, #0x370000

    fn all(code: &[u32]) -> Vec<(usize, Vec<u32>)> {
        let mut out = vec![];
        find(
            code.len(),
            |i| code[i],
            |i, v| out.push((i, (0..v.elements()).map(|k| v.element(k)).collect())),
        );
        out
    }

    fn one(insn: u32) -> Vec<u32> {
        let r = all(&[BIC_LEN, ORR_LEN4, VMSR_R0, insn, BIC_LEN, VMSR_R0, insn]);
        assert!(r.len() <= 1, "nothing after the end");
        r.into_iter().next().map_or(vec![], |(i, v)| {
            assert_eq!(i, 3);
            v
        })
    }

    // The encodings are from clang's assembler.
    #[test]
    fn a_vector_and_a_scalar() {
        // vmul.f32 s8, s16, s0 -> s8..s11, s16..s19, always s0
        assert_eq!(
            one(0xee28_4a00),
            [0xee28_4a00, 0xee68_4a80, 0xee29_5a00, 0xee69_5a80]
        );
    }

    #[test]
    fn two_vectors_go_round_in_their_banks() {
        // vadd.f32 s14, s14, s23 -> s14 s15 s8 s9; s23 s16 s17 s18
        assert_eq!(
            one(0xee37_7a2b),
            [0xee37_7a2b, 0xee77_7a88, 0xee34_4a28, 0xee74_4a89]
        );
    }

    #[test]
    fn moves_and_immediates() {
        // vmov.f32 s8, s16
        assert_eq!(
            one(0xeeb0_4a48),
            [0xeeb0_4a48, 0xeef0_4a68, 0xeeb0_5a49, 0xeef0_5a69]
        );
        // vmov.f32 s8, #1.0
        assert_eq!(
            one(0xeeb7_4a00),
            [0xeeb7_4a00, 0xeef7_4a00, 0xeeb7_5a00, 0xeef7_5a00]
        );
    }

    #[test]
    fn doubles_have_banks_of_four() {
        // vadd.f64 d6, d6, d8 with LEN 4 -> d6 d7 d4 d5; d8..d11
        assert_eq!(
            one(0xee36_6b08),
            [0xee36_6b08, 0xee37_7b09, 0xee34_4b0a, 0xee35_5b0b]
        );
    }

    #[test]
    fn what_is_not_a_vector_stays() {
        assert_eq!(one(0xee30_0a08), []); // vadd.f32 s0, s0, s16: first bank
        assert_eq!(one(0xeeb8_4ac8), []); // vcvt.f32.s32 s8, s16
        assert_eq!(one(0xeeb4_4a48), []); // vcmp.f32 s8, s16
        assert_eq!(one(0x7e28_4a00), []); // conditional: data
        assert_eq!(one(0xed90_4a00), []); // vldr
    }

    #[test]
    fn only_between_two_writes_of_a_length() {
        let v = 0xee28_4a00;
        assert_eq!(all(&[ORR_LEN4, VMSR_R0, v]), []); // no end
        assert_eq!(all(&[VMSR_R0, v, VMSR_R0]), []); // length unknown
        assert_eq!(all(&[0xe381_1803, VMSR_R0, v, VMSR_R0]), []); // another register
        // Two regions, one after the other.
        let two = [
            ORR_LEN4, VMSR_R0, v, BIC_LEN, VMSR_R0, v, ORR_LEN4, VMSR_R0, v, BIC_LEN, VMSR_R0,
        ];
        assert_eq!(all(&two).iter().map(|r| r.0).collect::<Vec<_>>(), [2, 8]);
        // A new length without going back to one first.
        let next = [
            ORR_LEN4,
            VMSR_R0,
            v,
            0xe380_0802,
            VMSR_R0,
            v,
            BIC_LEN,
            VMSR_R0,
        ];
        let r = all(&next);
        assert_eq!((r[0].1.len(), r[1].1.len()), (4, 3));
    }

    #[test]
    fn branches_reach_32_mib() {
        assert_eq!(branch(0x1000, 0x1008), Some(0xea00_0000));
        assert_eq!(branch(0x1000, 0x1000), Some(0xeaff_fffe));
        assert_eq!(branch(0, 0x0200_0004), Some(0xea7f_ffff));
        assert_eq!(branch(0, 0x0200_0008), None);
    }
}
