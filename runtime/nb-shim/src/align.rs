//! Misaligned loads and stores of several registers, for 32-bit programs
//! (syscalls.md section 9).
//!
//! An ARM processor takes `ldr` and `str` at any address, but `ldrd`, `strd`,
//! `ldm`, `stm` and the VFP ones only at a multiple of four. A 32-bit kernel
//! does such an access for the program, so nobody noticed; most 64-bit
//! kernels send SIGBUS. This does what the 32-bit kernel did. Pure logic,
//! unit-tested on the build machine; `trap.rs` calls it for the signal.

/// The guest's memory. Addresses may be misaligned.
pub trait Mem {
    fn read(&mut self, at: u32) -> u32;
    fn write(&mut self, at: u32, v: u32);
    fn half(&mut self, at: u32) -> u16;
}

/// r0 to pc, then cpsr.
pub type Regs = [u32; 17];
const PC: usize = 15;
const CPSR: usize = 16;
const THUMB: u32 = 1 << 5;

#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    /// A bit for each register, the lowest first in memory.
    Core(u16),
    /// Two registers; the second may be the lower one (Thumb).
    Pair(usize, usize),
    /// Words of the VFP registers, from s`first` on (d16 is "s32").
    Vfp { first: usize, words: usize },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Access {
    what: What,
    load: bool,
    /// The address of the first word.
    at: u32,
    /// The base register and its new value.
    back: Option<(usize, u32)>,
}

fn bit(w: u32, n: u32) -> bool {
    w >> n & 1 != 0
}

fn add(base: u32, up: bool, by: u32) -> u32 {
    if up {
        base.wrapping_add(by)
    } else {
        base.wrapping_sub(by)
    }
}

/// `ldm`, `stm`. `before`: the address changes before each word.
fn multiple(r: &Regs, n: usize, list: u16, load: bool, up: bool, before: bool) -> Access {
    let size = 4 * list.count_ones();
    let end = add(r[n], up, size);
    let low = if up { r[n] } else { end };
    Access {
        what: What::Core(list),
        load,
        at: if up == before {
            low.wrapping_add(4)
        } else {
            low
        },
        back: Some((n, end)),
    }
}

/// `ldrd`, `strd`: P, U and W in bits 24, 23 and 21 (ARM's places).
fn pair(r: &Regs, n: usize, t: [usize; 2], load: bool, pu_w: [bool; 3], by: u32) -> Access {
    let [pre, up, w] = pu_w;
    let to = add(r[n], up, by);
    Access {
        what: What::Pair(t[0], t[1]),
        load,
        at: if pre { to } else { r[n] },
        back: (w || !pre).then_some((n, to)),
    }
}

/// `vldr`, `vstr`, `vldm`, `vstm`: the same bits in ARM and Thumb code.
fn vfp(r: &Regs, w: u32) -> Option<Access> {
    if w & 0x0e00_0e00 != 0x0c00_0a00 {
        return None;
    }
    let (pre, up, wback, load) = (bit(w, 24), bit(w, 23), bit(w, 21), bit(w, 20));
    let (double, imm) = (bit(w, 8), w & 0xff);
    let n = (w >> 16 & 15) as usize;
    let (d, one) = ((w >> 12 & 15) as usize, bit(w, 22) as usize);
    let first = if double {
        (one << 4 | d) * 2
    } else {
        d << 1 | one
    };
    let to = add(r[n], up, 4 * imm);
    let (at, words, back) = match (pre, up, wback) {
        (true, _, false) => (to, 1 + double as usize, None),
        (false, true, _) => (r[n], imm as usize, wback.then_some((n, to))),
        (true, false, true) => (to, imm as usize, Some((n, to))),
        _ => return None,
    };
    // The old fldmx has one word more than its registers.
    let words = if double { words & !1 } else { words };
    (first + words <= if double { 64 } else { 32 }).then_some(Access {
        what: What::Vfp { first, words },
        load,
        at,
        back,
    })
}

/// An ARM instruction that is executed (its condition holds).
fn arm(r: &Regs, w: u32) -> Option<Access> {
    if w >> 28 == 15 {
        return None;
    }
    let (pre, up, s, wback, load) = (bit(w, 24), bit(w, 23), bit(w, 22), bit(w, 21), bit(w, 20));
    let n = (w >> 16 & 15) as usize;
    match w >> 25 & 7 {
        0 if w & 0xd0 == 0xd0 && !load => {
            let t = (w >> 12 & 15) as usize;
            if t & 1 != 0 || t == 14 || (!pre && wback) {
                return None;
            }
            let by = if s {
                w >> 4 & 0xf0 | w & 15
            } else {
                r[(w & 15) as usize]
            };
            Some(pair(r, n, [t, t + 1], !bit(w, 5), [pre, up, wback], by))
        }
        // With S it is for the kernel's own use.
        4 if !s && w as u16 != 0 => {
            let a = multiple(r, n, w as u16, load, up, pre);
            Some(Access {
                back: a.back.filter(|_| wback),
                ..a
            })
        }
        6 => vfp(r, w),
        _ => None,
    }
}

/// A 16-bit Thumb instruction.
fn thumb(r: &Regs, h: u16) -> Option<Access> {
    let list = h & 0xff;
    match h >> 9 {
        0x60..=0x67 => {
            let (n, load) = ((h >> 8 & 7) as usize, h >> 11 & 1 != 0);
            let a = multiple(r, n, list, load, true, false);
            Some(Access {
                back: a.back.filter(|_| !load || list >> n & 1 == 0),
                ..a
            })
        }
        0x5e => Some(multiple(
            r,
            13,
            list | (h >> 8 & 1) << 15,
            true,
            true,
            false,
        )),
        _ => None,
    }
    .filter(|a| a.what != What::Core(0))
}

/// A 32-bit Thumb instruction, its first half in the high bits.
fn thumb2(r: &Regs, w: u32) -> Option<Access> {
    let n = (w >> 16 & 15) as usize;
    let (pre, up, wback, load) = (bit(w, 24), bit(w, 23), bit(w, 21), bit(w, 20));
    match w >> 16 & 0xfe40 {
        0xe840 if pre || wback => {
            let t = [(w >> 12 & 15) as usize, (w >> 8 & 15) as usize];
            let by = 4 * (w & 0xff);
            Some(pair(r, n, t, load, [pre, up, wback], by))
        }
        0xe800 if pre != up && w as u16 != 0 => {
            let a = multiple(r, n, w as u16, load, up, pre);
            Some(Access {
                back: a.back.filter(|_| wback),
                ..a
            })
        }
        _ if w >> 28 == 14 => vfp(r, w),
        _ => None,
    }
}

/// The IT state's bits in cpsr, moved on by one instruction.
fn it_advance(cpsr: u32) -> u32 {
    let it = cpsr >> 8 & 0xfc | cpsr >> 25 & 3;
    let next = if it & 7 == 0 {
        0
    } else {
        it & 0xe0 | it << 1 & 0x1f
    };
    cpsr & !0x0600_fc00 | (next & 0xfc) << 8 | (next & 3) << 25
}

/// Does the instruction at pc, which the processor refused, and moves on.
/// `d` are the VFP registers d0 to d31. False, with nothing changed: it is
/// none of these, or its address is not misaligned.
pub fn fix(r: &mut Regs, d: Option<&mut [u64; 32]>, m: &mut impl Mem) -> bool {
    let pc = r[PC];
    let is_thumb = r[CPSR] & THUMB != 0;
    // As an operand pc is ahead, and rounded for a literal.
    let mut ops = *r;
    ops[PC] = pc.wrapping_add(if is_thumb { 4 } else { 8 }) & !3;
    let (access, size) = if !is_thumb {
        let w = m.half(pc) as u32 | (m.half(pc.wrapping_add(2)) as u32) << 16;
        (arm(&ops, w), 4)
    } else {
        let h = m.half(pc);
        if h >> 11 < 0x1d {
            (thumb(&ops, h), 2)
        } else {
            let w = (h as u32) << 16 | m.half(pc.wrapping_add(2)) as u32;
            (thumb2(&ops, w), 4)
        }
    };
    let Some(a) = access.filter(|a| a.at & 3 != 0) else {
        return false;
    };
    // A push: the caller's own data may be there, below the program's stack.
    // Nobody's stack pointer is misaligned.
    if !a.load && a.at.wrapping_sub(ops[13]) as i32 <= 0 && matches!(a.back, Some((13, _))) {
        return false;
    }
    let vfp = match (a.what, d) {
        (What::Vfp { .. }, None) => return false,
        (_, d) => d,
    };
    r[PC] = pc.wrapping_add(size);
    if is_thumb {
        r[CPSR] = it_advance(r[CPSR]);
    }
    // A loaded register wins over the new base.
    if let Some((n, v)) = a.back {
        r[n] = v;
    }
    let mut at = a.at;
    let mut word = |v: u32| {
        let here = at;
        at = at.wrapping_add(4);
        if a.load {
            m.read(here)
        } else {
            m.write(here, v);
            v
        }
    };
    let mut core = |i: usize| {
        let v = word(ops[i]);
        if a.load {
            r[i] = v;
        }
    };
    match a.what {
        What::Core(list) => (0..16).filter(|i| list >> i & 1 != 0).for_each(&mut core),
        What::Pair(t, t2) => {
            core(t);
            core(t2);
        }
        What::Vfp { first, words } => {
            if let Some(d) = vfp {
                for s in first..first + words {
                    let shift = 32 * (s & 1);
                    let v = word((d[s / 2] >> shift) as u32);
                    d[s / 2] = d[s / 2] & !(0xffff_ffff << shift) | (v as u64) << shift;
                }
            }
        }
    }
    // A load of pc is a jump, to Thumb code if the address is odd.
    if a.load && matches!(a.what, What::Core(list) if bit(list as u32, 15)) {
        let odd = r[PC] & 1 != 0;
        r[CPSR] = r[CPSR] & !THUMB | if odd { THUMB } else { 0 };
        r[PC] &= if odd { !1 } else { !3 };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: u32 = 0x100;

    struct Ram([u8; 512]);
    impl Mem for Ram {
        fn read(&mut self, at: u32) -> u32 {
            u32::from_le_bytes(self.0[at as usize..at as usize + 4].try_into().unwrap())
        }
        fn write(&mut self, at: u32, v: u32) {
            self.0[at as usize..at as usize + 4].copy_from_slice(&v.to_le_bytes());
        }
        fn half(&mut self, at: u32) -> u16 {
            u16::from_le_bytes(self.0[at as usize..at as usize + 2].try_into().unwrap())
        }
    }

    struct Cpu {
        r: Regs,
        d: [u64; 32],
        m: Ram,
    }

    /// rN is 0x1N1N1N1N, memory from AT counts bytes, the base is `base`.
    fn cpu(n: usize, base: u32) -> Cpu {
        let mut c = Cpu {
            r: core::array::from_fn(|i| 0x1010_1010 + 0x0101_0101 * i as u32),
            d: core::array::from_fn(|i| 0xd000_0000_5000_0000 + i as u64 * 0x1_0000_0001),
            m: Ram(core::array::from_fn(|i| i as u8)),
        };
        c.r[PC] = 0;
        c.r[CPSR] = 0x10;
        c.r[n] = base;
        c
    }

    impl Cpu {
        fn arm(&mut self, w: u32) -> bool {
            self.m.write(0, w);
            fix(&mut self.r, Some(&mut self.d), &mut self.m)
        }
        fn thumb(&mut self, h: u16, h2: u16) -> bool {
            self.r[CPSR] |= THUMB;
            self.m.write(0, h as u32 | (h2 as u32) << 16);
            fix(&mut self.r, Some(&mut self.d), &mut self.m)
        }
        fn mem(&mut self, at: u32) -> u32 {
            self.m.read(at)
        }
    }

    /// What `cpu`'s memory holds at `at`.
    fn old(at: u32) -> u32 {
        u32::from_le_bytes(core::array::from_fn(|i| (at as usize + i) as u8))
    }
    fn reg(i: u32) -> u32 {
        0x1010_1010 + 0x0101_0101 * i
    }

    // The encodings are from clang's assembler.
    #[test]
    fn the_graphics_encoders_strd() {
        let mut c = cpu(7, AT + 2);
        assert!(c.thumb(0xe9c7, 0x3004)); // strd r3, r0, [r7, #16]
        assert_eq!(c.mem(AT + 18), reg(3));
        assert_eq!(c.mem(AT + 22), reg(0));
        assert_eq!((c.r[7], c.r[PC]), (AT + 2, 4));
    }

    #[test]
    fn pairs() {
        let mut c = cpu(1, AT + 1);
        assert!(c.arm(0xe1c1_20d8)); // ldrd r2, r3, [r1, #8]
        assert_eq!((c.r[2], c.r[3]), (old(AT + 9), old(AT + 13)));
        assert_eq!((c.r[1], c.r[PC]), (AT + 1, 4));
        let mut c = cpu(1, AT + 1);
        assert!(c.arm(0xe0c1_20f8)); // strd r2, r3, [r1], #8
        assert_eq!((c.mem(AT + 1), c.mem(AT + 5)), (reg(2), reg(3)));
        assert_eq!(c.r[1], AT + 9);
        let mut c = cpu(1, AT + 9);
        assert!(c.thumb(0xe971, 0x2302)); // ldrd r2, r3, [r1, #-8]!
        assert_eq!((c.r[2], c.r[3]), (old(AT + 1), old(AT + 5)));
        assert_eq!(c.r[1], AT + 1);
        let mut c = cpu(1, AT + 1);
        c.r[4] = 4;
        assert!(c.arm(0xe181_20d4)); // ldrd r2, r3, [r1, r4]
        assert_eq!(c.r[2], old(AT + 5));
    }

    #[test]
    fn many_registers() {
        let mut c = cpu(1, AT + 2);
        assert!(c.arm(0xe8b1_001c)); // ldm r1!, {r2, r3, r4}
        assert_eq!(c.r[2..5], [old(AT + 2), old(AT + 6), old(AT + 10)]);
        assert_eq!(c.r[1], AT + 14);
        let mut c = cpu(1, AT + 2);
        assert!(c.arm(0xe981_000c)); // stmib r1, {r2, r3}
        assert_eq!((c.mem(AT + 6), c.mem(AT + 10)), (reg(2), reg(3)));
        assert_eq!(c.r[1], AT + 2);
        let mut c = cpu(1, AT + 10);
        assert!(c.arm(0xe921_000c)); // stmdb r1!, {r2, r3}
        assert_eq!((c.mem(AT + 2), c.mem(AT + 6)), (reg(2), reg(3)));
        assert_eq!(c.r[1], AT + 2);
        let mut c = cpu(1, AT + 10);
        assert!(c.arm(0xe811_000c)); // ldmda r1, {r2, r3}
        assert_eq!((c.r[2], c.r[3]), (old(AT + 6), old(AT + 10)));
        let mut c = cpu(1, AT + 10);
        assert!(c.thumb(0xe931, 0x000c)); // ldmdb r1!, {r2, r3}
        assert_eq!((c.r[2], c.r[1]), (old(AT + 2), AT + 2));
    }

    #[test]
    fn short_thumb() {
        let mut c = cpu(1, AT + 2);
        assert!(c.thumb(0xc90c, 0)); // ldm r1!, {r2, r3}
        assert_eq!((c.r[2], c.r[3]), (old(AT + 2), old(AT + 6)));
        assert_eq!((c.r[1], c.r[PC]), (AT + 10, 2));
        let mut c = cpu(1, AT + 2);
        assert!(c.thumb(0xc906, 0)); // ldm r1, {r1, r2}
        assert_eq!((c.r[1], c.r[2]), (old(AT + 2), old(AT + 6)));
    }

    #[test]
    fn a_loaded_pc_is_a_jump() {
        let mut c = cpu(13, AT + 2);
        c.m.write(AT + 6, 0x8001);
        assert!(c.thumb(0xbd04, 0)); // pop {r2, pc}
        assert_eq!((c.r[PC], c.r[CPSR] & THUMB), (0x8000, THUMB));
        let mut c = cpu(13, AT + 2);
        c.m.write(AT + 6, 0x8000);
        assert!(c.thumb(0xbd04, 0));
        assert_eq!((c.r[PC], c.r[CPSR] & THUMB), (0x8000, 0));
    }

    #[test]
    fn vfp_registers() {
        let mut c = cpu(1, AT + 2);
        assert!(c.arm(0xed91_0a01)); // vldr s0, [r1, #4]
        assert_eq!(c.d[0], 0xd000_0000_0000_0000 | old(AT + 6) as u64);
        let mut c = cpu(1, AT + 2);
        let d17 = c.d[17];
        assert!(c.thumb(0xedc1, 0x1b02)); // vstr d17, [r1, #8]
        assert_eq!(c.mem(AT + 10), d17 as u32);
        assert_eq!(c.mem(AT + 14), (d17 >> 32) as u32);
        let mut c = cpu(1, AT + 2);
        assert!(c.arm(0xecf1_0a03)); // vldm r1!, {s1, s2, s3}
        assert_eq!(c.d[0] as u32, 0x5000_0000);
        assert_eq!((c.d[0] >> 32) as u32, old(AT + 2));
        assert_eq!(c.d[1], (old(AT + 10) as u64) << 32 | old(AT + 6) as u64);
        assert_eq!(c.r[1], AT + 14);
        let mut c = cpu(1, AT + 18);
        assert!(c.arm(0xed21_8b04)); // vstmdb r1!, {d8, d9}
        assert_eq!((c.mem(AT + 2), c.r[1]), (0x5000_0008, AT + 2));
    }

    #[test]
    fn what_is_something_else_stays() {
        for w in [
            0xe1c1_20d8, // ldrd, but aligned
            0xe591_2000, // ldr
            0xe1b1_2f9f, // ldrexd
            0xe8d1_000c, // ldm with ^
            0xec53_2b11, // vmov r2, r3, d1
            0xf8d1_0a00, // rfe
        ] {
            let base = if w == 0xe1c1_20d8 { AT } else { AT + 2 };
            let mut c = cpu(1, base);
            let before = c.r;
            assert!(!c.arm(w), "{w:#x}");
            assert_eq!(c.r, before);
        }
        assert!(!cpu(1, AT + 2).thumb(0xe8d1, 0x237f)); // ldrexd
        assert!(!cpu(1, AT + 2).thumb(0x680a, 0)); // ldr
        assert!(!cpu(13, AT + 14).thumb(0xb50c, 0)); // push {r2, r3, lr}
        assert!(!cpu(13, AT + 14).arm(0xe92d_000c)); // push {r2, r3}
    }

    #[test]
    fn inside_an_it_block() {
        // ITTE EQ before its first instruction: 0000 0110.
        let c = 0x0000_0030 | 0b01 << 10 | 0b10 << 25;
        let c = it_advance(c);
        assert_eq!((c >> 8 & 0xfc | c >> 25 & 3) & 0xff, 0b0000_1100);
        let c = it_advance(it_advance(c));
        assert_eq!(c, 0x30);
    }
}
