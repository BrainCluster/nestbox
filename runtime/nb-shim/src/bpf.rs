//! seccomp-BPF program generator. Spec: docs/specs/syscalls.md section 1.
//!
//! The program is a linear chain of comparisons per architecture. A balanced
//! search would be shorter to execute; this form has no long jumps and is easy
//! to verify. The kernel JIT makes the difference small.

/// `struct sock_filter`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SockFilter {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

pub const RET_TRAP: u32 = 0x0003_0000;
pub const RET_ALLOW: u32 = 0x7fff_0000;

const LD_ABS: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
const JA: u16 = 0x05; // BPF_JMP | BPF_JA
const JEQ: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
const JGE: u16 = 0x35; // BPF_JMP | BPF_JGE | BPF_K
const RET: u16 = 0x06; // BPF_RET | BPF_K
const AND: u16 = 0x54; // BPF_ALU | BPF_AND | BPF_K

// Offsets into `struct seccomp_data` (little-endian).
const OFF_NR: u32 = 0;
const OFF_ARCH: u32 = 4;
const OFF_IP_LO: u32 = 8;
const OFF_IP_HI: u32 = 12;
const fn off_arg_lo(i: u8) -> u32 {
    16 + 8 * i as u32
}
const fn off_arg_hi(i: u8) -> u32 {
    20 + 8 * i as u32
}

/// A syscall that traps only for some argument values.
#[derive(Clone, Copy, Debug)]
pub enum Cond<'a> {
    /// Trap when the low word of argument `arg` is one of `values`.
    ArgIn { nr: u32, arg: u8, values: &'a [u32] },
    /// Trap when argument `arg` (a pointer) is not NULL.
    ArgNonZero { nr: u32, arg: u8 },
    /// Trap when the low word of argument `arg`, masked, equals `value`.
    ArgMaskEq {
        nr: u32,
        arg: u8,
        mask: u32,
        value: u32,
    },
}

/// Trap rules for one architecture.
#[derive(Clone, Copy, Debug)]
pub struct ArchSpec<'a> {
    pub audit_arch: u32,
    /// Syscalls made from `[zone_base, zone_base + zone_size)` are never trapped.
    pub zone_base: u64,
    pub zone_size: u32,
    /// A second range that is never trapped either: `nb-a32`'s zone, for
    /// the 64-bit side (card Y1, arm32-translation.md section 3.7).
    pub extra_zone: Option<(u64, u32)>,
    pub always: &'a [u32],
    pub conds: &'a [Cond<'a>],
}

struct Emitter<'a> {
    out: &'a mut [SockFilter],
    len: usize,
    overflow: bool,
}

impl Emitter<'_> {
    fn push(&mut self, code: u16, jt: u8, jf: u8, k: u32) {
        if self.len < self.out.len() {
            self.out[self.len] = SockFilter { code, jt, jf, k };
        } else {
            self.overflow = true;
        }
        self.len += 1;
    }
}

fn block_len(spec: &ArchSpec) -> usize {
    let mut n = 6 + 1 + 1; // zone check, LD nr, final RET ALLOW
    if spec.extra_zone.is_some() {
        n += 6;
    }
    n += 2 * spec.always.len();
    for c in spec.conds {
        n += match c {
            Cond::ArgIn { values, .. } => values.len() + 5,
            Cond::ArgNonZero { .. } => 7,
            Cond::ArgMaskEq { .. } => 6,
        };
    }
    n
}

// if ip in [base, base + size): ALLOW. Six instructions.
fn emit_zone(e: &mut Emitter, base: u64, size: u32) {
    let lo = base as u32;
    let hi = (base >> 32) as u32;
    e.push(LD_ABS, 0, 0, OFF_IP_HI);
    e.push(JEQ, 0, 4, hi);
    e.push(LD_ABS, 0, 0, OFF_IP_LO);
    e.push(JGE, 0, 2, lo);
    e.push(JGE, 1, 0, lo.wrapping_add(size));
    e.push(RET, 0, 0, RET_ALLOW);
}

fn emit_block(e: &mut Emitter, spec: &ArchSpec) {
    emit_zone(e, spec.zone_base, spec.zone_size);
    if let Some((base, size)) = spec.extra_zone {
        emit_zone(e, base, size);
    }
    e.push(LD_ABS, 0, 0, OFF_NR);

    for &nr in spec.always {
        e.push(JEQ, 0, 1, nr);
        e.push(RET, 0, 0, RET_TRAP);
    }
    for c in spec.conds {
        match *c {
            Cond::ArgIn { nr, arg, values } => {
                let k = values.len();
                assert!(k + 4 <= 255);
                e.push(JEQ, 0, (k + 4) as u8, nr);
                e.push(LD_ABS, 0, 0, off_arg_lo(arg));
                for (i, &v) in values.iter().enumerate() {
                    e.push(JEQ, (k - i) as u8, 0, v);
                }
                e.push(JA, 0, 0, 1);
                e.push(RET, 0, 0, RET_TRAP);
                e.push(LD_ABS, 0, 0, OFF_NR);
            }
            Cond::ArgNonZero { nr, arg } => {
                e.push(JEQ, 0, 6, nr);
                e.push(LD_ABS, 0, 0, off_arg_lo(arg));
                e.push(JEQ, 0, 2, 0);
                e.push(LD_ABS, 0, 0, off_arg_hi(arg));
                e.push(JEQ, 1, 0, 0);
                e.push(RET, 0, 0, RET_TRAP);
                e.push(LD_ABS, 0, 0, OFF_NR);
            }
            Cond::ArgMaskEq {
                nr,
                arg,
                mask,
                value,
            } => {
                e.push(JEQ, 0, 5, nr);
                e.push(LD_ABS, 0, 0, off_arg_lo(arg));
                e.push(AND, 0, 0, mask);
                e.push(JEQ, 0, 1, value);
                e.push(RET, 0, 0, RET_TRAP);
                e.push(LD_ABS, 0, 0, OFF_NR);
            }
        }
    }
    e.push(RET, 0, 0, RET_ALLOW);
}

/// Writes the filter program into `out`. Returns the number of instructions,
/// or `None` if `out` is too small.
pub fn build(specs: &[ArchSpec], out: &mut [SockFilter]) -> Option<usize> {
    let mut e = Emitter {
        out,
        len: 0,
        overflow: false,
    };
    e.push(LD_ABS, 0, 0, OFF_ARCH);
    for spec in specs {
        // if arch == spec: run its block (which always returns), else skip it.
        e.push(JEQ, 1, 0, spec.audit_arch);
        e.push(JA, 0, 0, block_len(spec) as u32);
        let start = e.len;
        emit_block(&mut e, spec);
        debug_assert_eq!(e.len - start, block_len(spec));
    }
    e.push(RET, 0, 0, RET_ALLOW);
    if e.overflow { None } else { Some(e.len) }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use nb_abi::{AUDIT_ARCH_AARCH64, AUDIT_ARCH_ARM, ZONE_BASE_ARM, ZONE_BASE_ARM64, ZONE_SIZE};
    use std::vec;
    use std::vec::Vec;

    struct Data {
        nr: u32,
        arch: u32,
        ip: u64,
        args: [u64; 6],
    }

    /// Minimal classic-BPF interpreter covering the opcodes the generator emits.
    fn run(prog: &[SockFilter], d: &Data) -> u32 {
        let load = |off: u32| -> u32 {
            match off {
                0 => d.nr,
                4 => d.arch,
                8 => d.ip as u32,
                12 => (d.ip >> 32) as u32,
                o if (16..64).contains(&o) => {
                    let a = d.args[((o - 16) / 8) as usize];
                    if (o - 16) % 8 == 0 {
                        a as u32
                    } else {
                        (a >> 32) as u32
                    }
                }
                _ => panic!("bad offset {off}"),
            }
        };
        let mut a = 0u32;
        let mut pc = 0usize;
        for _ in 0..10_000 {
            let i = prog[pc];
            pc += 1;
            match i.code {
                LD_ABS => a = load(i.k),
                JA => pc += i.k as usize,
                JEQ => pc += if a == i.k { i.jt } else { i.jf } as usize,
                JGE => pc += if a >= i.k { i.jt } else { i.jf } as usize,
                AND => a &= i.k,
                RET => return i.k,
                c => panic!("unexpected opcode {c:#x}"),
            }
        }
        panic!("program did not terminate");
    }

    fn program() -> Vec<SockFilter> {
        let specs = [
            ArchSpec {
                audit_arch: AUDIT_ARCH_AARCH64,
                zone_base: ZONE_BASE_ARM64,
                zone_size: ZONE_SIZE as u32,
                extra_zone: None,
                always: &[56, 79, 221],
                conds: &[
                    Cond::ArgIn {
                        nr: 167,
                        arg: 0,
                        values: &[22, 38],
                    },
                    Cond::ArgNonZero { nr: 22, arg: 4 },
                    Cond::ArgMaskEq {
                        nr: 29,
                        arg: 1,
                        mask: 0xff00,
                        value: 0x4500,
                    },
                ],
            },
            ArchSpec {
                audit_arch: AUDIT_ARCH_ARM,
                zone_base: ZONE_BASE_ARM,
                zone_size: ZONE_SIZE as u32,
                extra_zone: None,
                always: &[5, 322],
                conds: &[Cond::ArgNonZero { nr: 346, arg: 4 }],
            },
        ];
        let mut out = vec![SockFilter::default(); 256];
        let n = build(&specs, &mut out).unwrap();
        out.truncate(n);
        out
    }

    fn d(arch: u32, nr: u32, ip: u64, args: [u64; 6]) -> Data {
        Data { nr, arch, ip, args }
    }

    #[test]
    fn extra_zone_is_allowed() {
        // Card Y1: nb-a32's zone is a second untrapped range on arm64.
        let specs = [ArchSpec {
            audit_arch: AUDIT_ARCH_AARCH64,
            zone_base: ZONE_BASE_ARM64,
            zone_size: ZONE_SIZE as u32,
            extra_zone: Some((nb_abi::ZONE_BASE_A32, nb_abi::ZONE_SIZE_A32 as u32)),
            always: &[56],
            conds: &[Cond::ArgNonZero { nr: 22, arg: 4 }],
        }];
        let mut p = vec![SockFilter::default(); 64];
        let n = build(&specs, &mut p).unwrap();
        p.truncate(n);
        let a32 = nb_abi::ZONE_BASE_A32;
        let end = a32 + nb_abi::ZONE_SIZE_A32;
        for (ip, want) in [
            (a32, RET_ALLOW),
            (end - 4, RET_ALLOW),
            (end, RET_TRAP),
            (a32 - 4, RET_TRAP),
            (ZONE_BASE_ARM64 + 8, RET_ALLOW),
            (0x55_5555_0000, RET_TRAP),
        ] {
            assert_eq!(
                run(&p, &d(AUDIT_ARCH_AARCH64, 56, ip, [0; 6])),
                want,
                "ip {ip:#x}"
            );
        }
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_AARCH64, 22, a32 + 16, [0, 0, 0, 0, 1, 0])),
            RET_ALLOW
        );
        assert_eq!(
            run(
                &p,
                &d(AUDIT_ARCH_AARCH64, 22, 0x55_0000, [0, 0, 0, 0, 1, 0])
            ),
            RET_TRAP
        );
    }

    #[test]
    fn always_trapped() {
        let p = program();
        let ip = 0x55_5555_0000;
        assert_eq!(run(&p, &d(AUDIT_ARCH_AARCH64, 56, ip, [0; 6])), RET_TRAP);
        assert_eq!(run(&p, &d(AUDIT_ARCH_AARCH64, 221, ip, [0; 6])), RET_TRAP);
        assert_eq!(run(&p, &d(AUDIT_ARCH_AARCH64, 63, ip, [0; 6])), RET_ALLOW);
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_ARM, 5, 0xAAAA_0000, [0; 6])),
            RET_TRAP
        );
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_ARM, 322, 0xAAAA_0000, [0; 6])),
            RET_TRAP
        );
        // arm64 number 56 means something else on arm and must not trap there.
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_ARM, 56, 0xAAAA_0000, [0; 6])),
            RET_ALLOW
        );
    }

    #[test]
    fn masked_argument() {
        let p = program();
        let ip = 0x55_5555_0000;
        let call = |req: u64| run(&p, &d(AUDIT_ARCH_AARCH64, 29, ip, [3, req, 0, 0, 0, 0]));
        // EVIOCGVERSION, EVIOCGBIT(EV_KEY, 96): type 'E', any direction and size.
        assert_eq!(call(0x8004_4501), RET_TRAP);
        assert_eq!(call(0x8060_4521), RET_TRAP);
        // Another type, and a syscall that follows the entry in the chain.
        assert_eq!(call(0x8004_4601), RET_ALLOW);
        assert_eq!(call(0x5401), RET_ALLOW);
        assert_eq!(run(&p, &d(AUDIT_ARCH_AARCH64, 221, ip, [0; 6])), RET_TRAP);
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_AARCH64, 30, ip, [3, 0x4501, 0, 0, 0, 0])),
            RET_ALLOW
        );
    }

    #[test]
    fn zone_is_exempt() {
        let p = program();
        for ip in [
            ZONE_BASE_ARM64,
            ZONE_BASE_ARM64 + 0x1234,
            ZONE_BASE_ARM64 + ZONE_SIZE - 4,
        ] {
            assert_eq!(
                run(&p, &d(AUDIT_ARCH_AARCH64, 56, ip, [0; 6])),
                RET_ALLOW,
                "{ip:#x}"
            );
        }
        for ip in [
            ZONE_BASE_ARM64 - 4,
            ZONE_BASE_ARM64 + ZONE_SIZE,
            0x1234,
            0x21_0000_0000,
        ] {
            assert_eq!(
                run(&p, &d(AUDIT_ARCH_AARCH64, 56, ip, [0; 6])),
                RET_TRAP,
                "{ip:#x}"
            );
        }
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_ARM, 5, ZONE_BASE_ARM + 8, [0; 6])),
            RET_ALLOW
        );
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_ARM, 5, ZONE_BASE_ARM - 8, [0; 6])),
            RET_TRAP
        );
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_ARM, 5, 0xC000_0000, [0; 6])),
            RET_TRAP
        );
    }

    #[test]
    fn conditional_entries() {
        let p = program();
        let ip = 0x7000_0000;
        let a = |v: u64| [v, 0, 0, 0, 0, 0];
        assert_eq!(run(&p, &d(AUDIT_ARCH_AARCH64, 167, ip, a(22))), RET_TRAP);
        assert_eq!(run(&p, &d(AUDIT_ARCH_AARCH64, 167, ip, a(38))), RET_TRAP);
        assert_eq!(run(&p, &d(AUDIT_ARCH_AARCH64, 167, ip, a(15))), RET_ALLOW);
        let sig = |v: u64| [0, 0, 0, 0, v, 0];
        assert_eq!(run(&p, &d(AUDIT_ARCH_AARCH64, 22, ip, sig(0))), RET_ALLOW);
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_AARCH64, 22, ip, sig(0x7f_0000_1000))),
            RET_TRAP
        );
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_AARCH64, 22, ip, sig(0x1_0000_0000))),
            RET_TRAP
        );
        assert_eq!(
            run(&p, &d(AUDIT_ARCH_ARM, 346, ip, sig(0xbeef_0000))),
            RET_TRAP
        );
        assert_eq!(run(&p, &d(AUDIT_ARCH_ARM, 346, ip, sig(0))), RET_ALLOW);
        // A syscall listed after conditional entries is still evaluated correctly.
        assert_eq!(run(&p, &d(AUDIT_ARCH_AARCH64, 999, ip, a(22))), RET_ALLOW);
    }

    #[test]
    fn other_arch_allowed_and_overflow_detected() {
        let p = program();
        assert_eq!(run(&p, &d(0xC000_003E, 56, 0, [0; 6])), RET_ALLOW);
        let mut small = [SockFilter::default(); 4];
        let spec = ArchSpec {
            audit_arch: 1,
            zone_base: 0,
            zone_size: 1,
            extra_zone: None,
            always: &[1, 2, 3],
            conds: &[],
        };
        assert_eq!(build(&[spec], &mut small), None);
    }
}
