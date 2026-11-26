//! Minimal ELF32/ELF64 header and program-header parser (little-endian).

pub const ET_EXEC: u16 = 2;
pub const ET_DYN: u16 = 3;
pub const EM_ARM: u16 = 40;
pub const EM_AARCH64: u16 = 183;

pub const PT_LOAD: u32 = 1;
pub const PT_INTERP: u32 = 3;
pub const PT_PHDR: u32 = 6;

pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;
pub const PF_R: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    /// Not an ELF file, or one this code does not handle.
    BadFormat,
    /// The buffer does not contain the complete header or program-header table.
    Truncated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub is64: bool,
    pub etype: u16,
    pub machine: u16,
    pub entry: u64,
    pub phoff: u64,
    pub phentsize: u16,
    pub phnum: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Phdr {
    pub ptype: u32,
    pub flags: u32,
    pub offset: u64,
    pub vaddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub align: u64,
}

fn u16at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn u64at(b: &[u8], o: usize) -> u64 {
    u32at(b, o) as u64 | (u32at(b, o + 4) as u64) << 32
}

/// True if `buf` starts with the ELF magic.
pub fn is_elf(buf: &[u8]) -> bool {
    buf.len() >= 4 && &buf[..4] == b"\x7fELF"
}

/// Parses the file header. `buf` is the beginning of the file.
pub fn parse_header(buf: &[u8]) -> Result<Header, ElfError> {
    if !is_elf(buf) {
        return Err(ElfError::BadFormat);
    }
    if buf.len() < 20 {
        return Err(ElfError::Truncated);
    }
    let is64 = match buf[4] {
        1 => false,
        2 => true,
        _ => return Err(ElfError::BadFormat),
    };
    if buf[5] != 1 {
        return Err(ElfError::BadFormat); // big-endian
    }
    if buf.len() < if is64 { 64 } else { 52 } {
        return Err(ElfError::Truncated);
    }
    let h = if is64 {
        Header {
            is64,
            etype: u16at(buf, 16),
            machine: u16at(buf, 18),
            entry: u64at(buf, 24),
            phoff: u64at(buf, 32),
            phentsize: u16at(buf, 54),
            phnum: u16at(buf, 56),
        }
    } else {
        Header {
            is64,
            etype: u16at(buf, 16),
            machine: u16at(buf, 18),
            entry: u32at(buf, 24) as u64,
            phoff: u32at(buf, 28) as u64,
            phentsize: u16at(buf, 42),
            phnum: u16at(buf, 44),
        }
    };
    if h.etype != ET_EXEC && h.etype != ET_DYN {
        return Err(ElfError::BadFormat);
    }
    if h.phentsize as usize != if is64 { 56 } else { 32 } || h.phnum == 0 {
        return Err(ElfError::BadFormat);
    }
    Ok(h)
}

/// Returns program header `index`. `buf` is the beginning of the file and
/// must contain the whole program-header table.
pub fn phdr(buf: &[u8], h: &Header, index: u16) -> Result<Phdr, ElfError> {
    if index >= h.phnum {
        return Err(ElfError::BadFormat);
    }
    let o = h.phoff as usize + index as usize * h.phentsize as usize;
    if o.checked_add(h.phentsize as usize)
        .is_none_or(|end| end > buf.len())
    {
        return Err(ElfError::Truncated);
    }
    Ok(if h.is64 {
        Phdr {
            ptype: u32at(buf, o),
            flags: u32at(buf, o + 4),
            offset: u64at(buf, o + 8),
            vaddr: u64at(buf, o + 16),
            filesz: u64at(buf, o + 32),
            memsz: u64at(buf, o + 40),
            align: u64at(buf, o + 48),
        }
    } else {
        Phdr {
            ptype: u32at(buf, o),
            offset: u32at(buf, o + 4) as u64,
            vaddr: u32at(buf, o + 8) as u64,
            filesz: u32at(buf, o + 16) as u64,
            memsz: u32at(buf, o + 20) as u64,
            flags: u32at(buf, o + 24),
            align: u32at(buf, o + 28) as u64,
        }
    })
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec;
    use std::vec::Vec;

    fn elf64() -> Vec<u8> {
        let mut b = vec![0u8; 64 + 2 * 56];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 2;
        b[5] = 1;
        b[16..18].copy_from_slice(&ET_DYN.to_le_bytes());
        b[18..20].copy_from_slice(&EM_AARCH64.to_le_bytes());
        b[24..32].copy_from_slice(&0x1234u64.to_le_bytes());
        b[32..40].copy_from_slice(&64u64.to_le_bytes());
        b[54..56].copy_from_slice(&56u16.to_le_bytes());
        b[56..58].copy_from_slice(&2u16.to_le_bytes());
        let p = 64 + 56;
        b[p..p + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
        b[p + 4..p + 8].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
        b[p + 8..p + 16].copy_from_slice(&0x1000u64.to_le_bytes());
        b[p + 16..p + 24].copy_from_slice(&0x2000u64.to_le_bytes());
        b[p + 32..p + 40].copy_from_slice(&0x300u64.to_le_bytes());
        b[p + 40..p + 48].copy_from_slice(&0x400u64.to_le_bytes());
        b[p + 48..p + 56].copy_from_slice(&0x1000u64.to_le_bytes());
        b
    }

    fn elf32() -> Vec<u8> {
        let mut b = vec![0u8; 52 + 32];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 1;
        b[5] = 1;
        b[16..18].copy_from_slice(&ET_EXEC.to_le_bytes());
        b[18..20].copy_from_slice(&EM_ARM.to_le_bytes());
        b[24..28].copy_from_slice(&0x8001u32.to_le_bytes());
        b[28..32].copy_from_slice(&52u32.to_le_bytes());
        b[42..44].copy_from_slice(&32u16.to_le_bytes());
        b[44..46].copy_from_slice(&1u16.to_le_bytes());
        let p = 52;
        b[p..p + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
        b[p + 4..p + 8].copy_from_slice(&0x0u32.to_le_bytes());
        b[p + 8..p + 12].copy_from_slice(&0x8000u32.to_le_bytes());
        b[p + 16..p + 20].copy_from_slice(&0x100u32.to_le_bytes());
        b[p + 20..p + 24].copy_from_slice(&0x180u32.to_le_bytes());
        b[p + 24..p + 28].copy_from_slice(&(PF_R | PF_W).to_le_bytes());
        b[p + 28..p + 32].copy_from_slice(&0x1000u32.to_le_bytes());
        b
    }

    #[test]
    fn parses_elf64() {
        let b = elf64();
        let h = parse_header(&b).unwrap();
        assert!(h.is64);
        assert_eq!(
            (h.etype, h.machine, h.entry, h.phnum),
            (ET_DYN, EM_AARCH64, 0x1234, 2)
        );
        let p = phdr(&b, &h, 1).unwrap();
        assert_eq!(
            p,
            Phdr {
                ptype: PT_LOAD,
                flags: PF_R | PF_X,
                offset: 0x1000,
                vaddr: 0x2000,
                filesz: 0x300,
                memsz: 0x400,
                align: 0x1000
            }
        );
        assert_eq!(phdr(&b, &h, 2), Err(ElfError::BadFormat));
    }

    #[test]
    fn parses_elf32() {
        let b = elf32();
        let h = parse_header(&b).unwrap();
        assert!(!h.is64);
        assert_eq!((h.etype, h.machine, h.entry), (ET_EXEC, EM_ARM, 0x8001));
        let p = phdr(&b, &h, 0).unwrap();
        assert_eq!(
            (p.vaddr, p.filesz, p.memsz, p.flags),
            (0x8000, 0x100, 0x180, PF_R | PF_W)
        );
    }

    #[test]
    fn rejects_bad_files() {
        assert_eq!(
            parse_header(b"#!/system/bin/sh\n"),
            Err(ElfError::BadFormat)
        );
        assert_eq!(parse_header(b"\x7fELF"), Err(ElfError::Truncated));
        let b = elf64();
        assert_eq!(parse_header(&b[..40]), Err(ElfError::Truncated));
        let h = parse_header(&b).unwrap();
        assert_eq!(phdr(&b[..64 + 56 + 10], &h, 1), Err(ElfError::Truncated));
        let mut big = b.clone();
        big[5] = 2;
        assert_eq!(parse_header(&big), Err(ElfError::BadFormat));
    }
}
