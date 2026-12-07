//! The BPF maps a guest's bpfloader would have pinned (card E11).
//!
//! An app may not use the kernel's BPF, so Nestbox loads no programs and the
//! shim answers `bpf` itself (nb-shim `ebpf.rs`). From Android 13 on, the
//! users of a map check its key and value sizes (`BPF_OBJ_GET_INFO_BY_FD`)
//! and abort when they differ: netd, gpuservice. The sizes are in the
//! image's BPF objects, ELF files whose `maps` section holds one definition
//! per map (`struct bpf_map_def`: type, key size, value size, max entries,
//! flags, then fields that changed between versions), named by symbols.
//!
//! For each map, the supervisor writes the kernel's `struct bpf_map_info`
//! (80 bytes) to `<run>/bpf/<pin path below /sys/fs/bpf>`; the shim opens
//! that file as the map's descriptor and reads it back for the info query.
//! The pin path is bpfloader's: `<prefix>map_<object>_<map>`, the prefix
//! given by the directory the object is in.

use std::fs;
use std::io;
use std::path::Path;

/// One map: its name and the first five fields of its definition.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct MapDef {
    pub name: String,
    pub map_type: u32,
    pub key_size: u32,
    pub value_size: u32,
    pub max_entries: u32,
    pub flags: u32,
}

/// Size of `struct bpf_map_info` up to `btf_value_type_id` (Linux 5.x).
pub const INFO_LEN: usize = 80;

fn u16le(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?))
}
fn u32le(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?))
}
fn u64le(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(d.get(at..at + 8)?.try_into().ok()?))
}
fn cstr(d: &[u8], at: usize) -> Option<&str> {
    let rest = d.get(at..)?;
    let end = rest.iter().position(|&b| b == 0)?;
    std::str::from_utf8(&rest[..end]).ok()
}

/// The maps defined in a 64-bit little-endian BPF object; empty when it has
/// none or is not one.
pub fn parse(d: &[u8]) -> Vec<MapDef> {
    parse_opt(d).unwrap_or_default()
}

fn parse_opt(d: &[u8]) -> Option<Vec<MapDef>> {
    if d.get(..4)? != b"\x7fELF" || *d.get(4)? != 2 || *d.get(5)? != 1 {
        return None;
    }
    let shoff = u64le(d, 0x28)? as usize;
    let shentsize = u16le(d, 0x3a)? as usize;
    let shnum = u16le(d, 0x3c)? as usize;
    let shstrndx = u16le(d, 0x3e)? as usize;
    // (name, type, offset, size, link) of each section.
    let mut secs = Vec::with_capacity(shnum);
    for i in 0..shnum {
        let at = shoff.checked_add(i.checked_mul(shentsize)?)?;
        secs.push((
            u32le(d, at)? as usize,
            u32le(d, at + 4)?,
            u64le(d, at + 0x18)? as usize,
            u64le(d, at + 0x20)? as usize,
            u32le(d, at + 0x28)? as usize,
        ));
    }
    let names = secs.get(shstrndx)?.2;
    let maps = secs
        .iter()
        .position(|s| cstr(d, names + s.0) == Some("maps"))?;
    const SHT_SYMTAB: u32 = 2;
    let sym = secs.iter().find(|s| s.1 == SHT_SYMTAB)?;
    let strtab = secs.get(sym.4)?.2;
    let mut out = Vec::new();
    for i in 0..sym.3 / 24 {
        let at = sym.2 + i * 24;
        let (st_name, st_shndx, st_value) = (
            u32le(d, at)? as usize,
            u16le(d, at + 6)? as usize,
            u64le(d, at + 8)?,
        );
        if st_shndx != maps {
            continue;
        }
        let def = secs[maps].2.checked_add(st_value as usize)?;
        let name = cstr(d, strtab + st_name)?;
        if name.is_empty() {
            continue;
        }
        out.push(MapDef {
            name: name.to_string(),
            map_type: u32le(d, def)?,
            key_size: u32le(d, def + 4)?,
            value_size: u32le(d, def + 8)?,
            max_entries: u32le(d, def + 12)?,
            flags: u32le(d, def + 16)?,
        });
    }
    Some(out)
}

/// `struct bpf_map_info` for `m`, with map id `id`.
pub fn info(m: &MapDef, id: u32) -> [u8; INFO_LEN] {
    let mut b = [0u8; INFO_LEN];
    for (i, v) in [
        m.map_type,
        id,
        m.key_size,
        m.value_size,
        m.max_entries,
        m.flags,
    ]
    .iter()
    .enumerate()
    {
        b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    let n = m.name.len().min(15);
    b[24..24 + n].copy_from_slice(&m.name.as_bytes()[..n]);
    b
}

/// The object's name as bpfloader takes it: the file name without `.o`
/// and without an `@<version>` suffix.
pub fn object_name(file: &str) -> Option<&str> {
    let stem = file.strip_suffix(".o")?;
    Some(stem.split('@').next().unwrap_or(stem))
}

/// Writes the records for the maps of every object in `root`'s BPF
/// directories to `out` (emptied first). Returns how many were written.
pub fn write_all(root: &Path, out: &Path) -> io::Result<usize> {
    let _ = crate::rmtree::remove_tree(out);
    // (directory in the guest, prefix of its pins)
    let mut dirs: Vec<(std::path::PathBuf, String)> =
        vec![(root.join("system/etc/bpf"), String::new())];
    let teth = root.join("apex/com.android.tethering/etc/bpf");
    dirs.push((teth.clone(), "tethering/".into()));
    if let Ok(rd) = fs::read_dir(&teth) {
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                let sub = e.file_name().to_string_lossy().into_owned();
                dirs.push((e.path(), format!("{sub}/")));
            }
        }
    }
    let mut id = 1;
    for (dir, prefix) in dirs {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            let Some(obj) = object_name(&file) else {
                continue;
            };
            let Ok(d) = fs::read(e.path()) else {
                continue;
            };
            for m in parse(&d) {
                let p = out.join(format!("{prefix}map_{obj}_{}", m.name));
                if let Some(parent) = p.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&p, info(&m, id))?;
                id += 1;
            }
        }
    }
    Ok(id as usize - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal BPF object: sections null, .shstrtab, maps, .strtab,
    /// .symtab, with two maps of 116-byte definitions.
    fn object() -> Vec<u8> {
        let shstr = b"\0.shstrtab\0maps\0.strtab\0.symtab\0".to_vec();
        let strtab = b"\0cookie_tag_map\0configuration_map\0".to_vec();
        let mut maps = vec![0u8; 232];
        for (i, v) in [1u32, 8, 8, 10000, 0].iter().enumerate() {
            maps[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        for (i, v) in [2u32, 4, 4, 2, 0].iter().enumerate() {
            maps[116 + i * 4..116 + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        let mut sym = vec![0u8; 24 * 3];
        let entry = |s: &mut Vec<u8>, i: usize, name: u32, value: u64| {
            let at = i * 24;
            s[at..at + 4].copy_from_slice(&name.to_le_bytes());
            s[at + 6..at + 8].copy_from_slice(&2u16.to_le_bytes());
            s[at + 8..at + 16].copy_from_slice(&value.to_le_bytes());
        };
        entry(&mut sym, 1, 1, 0);
        entry(&mut sym, 2, 16, 116);
        let mut d = vec![0u8; 64];
        let place = |d: &mut Vec<u8>, b: &[u8]| {
            let at = d.len();
            d.extend_from_slice(b);
            at
        };
        let o_shstr = place(&mut d, &shstr);
        let o_maps = place(&mut d, &maps);
        let o_str = place(&mut d, &strtab);
        let o_sym = place(&mut d, &sym);
        let shoff = d.len();
        // (name, type, offset, size, link)
        let secs = [
            (0u32, 0u32, 0usize, 0usize, 0u32),
            (1, 3, o_shstr, shstr.len(), 0),
            (11, 1, o_maps, maps.len(), 0),
            (16, 3, o_str, strtab.len(), 0),
            (24, 2, o_sym, sym.len(), 3),
        ];
        for s in secs {
            let mut h = vec![0u8; 64];
            h[0..4].copy_from_slice(&s.0.to_le_bytes());
            h[4..8].copy_from_slice(&s.1.to_le_bytes());
            h[0x18..0x20].copy_from_slice(&(s.2 as u64).to_le_bytes());
            h[0x20..0x28].copy_from_slice(&(s.3 as u64).to_le_bytes());
            h[0x28..0x2c].copy_from_slice(&s.4.to_le_bytes());
            d.extend_from_slice(&h);
        }
        d[..4].copy_from_slice(b"\x7fELF");
        d[4] = 2;
        d[5] = 1;
        d[0x28..0x30].copy_from_slice(&(shoff as u64).to_le_bytes());
        d[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        d[0x3c..0x3e].copy_from_slice(&5u16.to_le_bytes());
        d[0x3e..0x40].copy_from_slice(&1u16.to_le_bytes());
        d
    }

    #[test]
    fn maps_are_read_from_their_section() {
        let m = parse(&object());
        assert_eq!(m.len(), 2);
        assert_eq!(
            (
                m[0].name.as_str(),
                m[0].map_type,
                m[0].key_size,
                m[0].value_size,
                m[0].max_entries
            ),
            ("cookie_tag_map", 1, 8, 8, 10000)
        );
        assert_eq!(
            (
                m[1].name.as_str(),
                m[1].map_type,
                m[1].key_size,
                m[1].value_size
            ),
            ("configuration_map", 2, 4, 4)
        );
    }

    #[test]
    fn the_info_record_has_the_kernels_layout() {
        let i = info(&parse(&object())[1], 7);
        let w = |at: usize| u32::from_le_bytes(i[at..at + 4].try_into().unwrap());
        assert_eq!((w(0), w(4), w(8), w(12), w(16)), (2, 7, 4, 4, 2));
        assert_eq!(&i[24..39], b"configuration_m");
        assert_eq!(i[39], 0);
    }

    #[test]
    fn object_names_drop_the_version() {
        assert_eq!(object_name("netd.o"), Some("netd"));
        assert_eq!(object_name("clatd.o@btf"), None);
        assert_eq!(object_name("offload@mainline.o"), Some("offload"));
        assert_eq!(object_name("x.so"), None);
    }

    #[test]
    fn junk_is_not_an_object() {
        assert!(parse(b"not an elf").is_empty());
        assert!(parse(&object()[..100]).is_empty());
    }
}
