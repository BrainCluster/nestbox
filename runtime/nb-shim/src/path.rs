//! Path translation: pure functions over byte slices. Spec: docs/specs/paths.md.

use nb_abi::errno::ENAMETOOLONG;
use nb_abi::{PATH_MAX, ProcState};

/// Result of [`normalize`].
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Norm {
    pub len: usize,
    /// The input ended in `/` or `/.`, so the caller must enforce directory semantics.
    pub must_be_dir: bool,
}

/// Lexically normalises an absolute guest path (SP3 section 3) into `out`.
///
/// `input` must start with `/`. `out` must hold at least `PATH_MAX` bytes.
/// Returns `Err(ENAMETOOLONG)` if the result exceeds `PATH_MAX`.
pub fn normalize(input: &[u8], out: &mut [u8]) -> Result<Norm, i32> {
    debug_assert!(input.first() == Some(&b'/'));
    let cap = out.len().min(PATH_MAX);
    let mut len = 0usize;
    let mut last_was_dir_marker = false;

    for comp in input.split(|&b| b == b'/') {
        match comp {
            b"" => last_was_dir_marker = true,
            b"." => last_was_dir_marker = true,
            b".." => {
                // Drop the previous component; at the root there is nothing to drop.
                while len > 0 && out[len - 1] != b'/' {
                    len -= 1;
                }
                len = len.saturating_sub(1);
                last_was_dir_marker = true;
            }
            _ => {
                if len + 1 + comp.len() > cap {
                    return Err(ENAMETOOLONG);
                }
                out[len] = b'/';
                out[len + 1..len + 1 + comp.len()].copy_from_slice(comp);
                len += 1 + comp.len();
                last_was_dir_marker = false;
            }
        }
    }

    if len == 0 {
        out[0] = b'/';
        return Ok(Norm {
            len: 1,
            must_be_dir: false,
        });
    }
    // A bare ".." at the end names a directory but the spec's table only
    // flags an explicit trailing "/" or "/.".
    let trailing = input.ends_with(b"/") || input.ends_with(b"/.");
    Ok(Norm {
        len,
        must_be_dir: trailing && last_was_dir_marker,
    })
}

/// Joins `base` (absolute) and `rel` with a slash into `out`, without normalising.
pub fn join(base: &[u8], rel: &[u8], out: &mut [u8]) -> Result<usize, i32> {
    let n = base.len() + 1 + rel.len();
    if n > out.len() {
        return Err(ENAMETOOLONG);
    }
    out[..base.len()].copy_from_slice(base);
    out[base.len()] = b'/';
    out[base.len() + 1..n].copy_from_slice(rel);
    Ok(n)
}

/// True if `path` equals `prefix` or continues it at a component boundary.
fn has_prefix(path: &[u8], prefix: &[u8]) -> bool {
    path.starts_with(prefix) && (path.len() == prefix.len() || path[prefix.len()] == b'/')
}

fn concat(a: &[u8], b: &[u8], out: &mut [u8]) -> Result<usize, i32> {
    let n = a.len() + b.len();
    if n > out.len() {
        return Err(ENAMETOOLONG);
    }
    out[..a.len()].copy_from_slice(a);
    out[a.len()..n].copy_from_slice(b);
    Ok(n)
}

/// Maps a normalised guest path to a host path (SP3 section 4).
pub fn to_host(st: &ProcState, guest: &[u8], out: &mut [u8]) -> Result<usize, i32> {
    let mut best: Option<usize> = None;
    for i in 0..(st.n_bindings as usize).min(st.bindings.len()) {
        let g = st.bindings[i].guest.as_bytes();
        if has_prefix(guest, g) && best.is_none_or(|b| st.bindings[b].guest.len < g.len() as u16) {
            best = Some(i);
        }
    }
    match best {
        Some(i) => {
            let b = &st.bindings[i];
            concat(b.host.as_bytes(), &guest[b.guest.len as usize..], out)
        }
        // The root itself maps to ROOT, not "ROOT/".
        None if guest == b"/" => concat(st.root.as_bytes(), b"", out),
        None => concat(st.root.as_bytes(), guest, out),
    }
}

/// Where the guest sees its SD card (paths.md section 5a).
const CARDS: [&[u8]; 6] = [
    b"/sdcard",
    b"/storage",
    b"/data/media",
    b"/mnt/sdcard",
    b"/mnt/media_rw",
    b"/mnt/runtime",
];

/// True for a path below one of the SD card's places.
pub fn on_card(guest: &[u8]) -> bool {
    CARDS
        .iter()
        .any(|c| guest.len() > c.len() + 1 && has_prefix(guest, c))
}

/// Finds `name` without regard to ASCII case among the `linux_dirent64`
/// records in `buf`, and copies the name as it is written into `out`.
pub fn find_ignoring_case(buf: &[u8], name: &[u8], out: &mut [u8]) -> bool {
    let mut at = 0;
    while at + 19 < buf.len() {
        let len = u16::from_ne_bytes([buf[at + 16], buf[at + 17]]) as usize;
        if len < 20 || at + len > buf.len() {
            return false;
        }
        let rec = &buf[at + 19..at + len];
        let n = rec.iter().position(|&b| b == 0).unwrap_or(rec.len());
        if rec[..n].eq_ignore_ascii_case(name) && out.len() == n {
            out.copy_from_slice(&rec[..n]);
            return true;
        }
        at += len;
    }
    false
}

/// Maps a host path back to the guest namespace (SP3 section 6). Paths that
/// belong to neither the root nor a binding are returned unchanged.
pub fn to_guest(st: &ProcState, host: &[u8], out: &mut [u8]) -> Result<usize, i32> {
    let root = st.root.as_bytes();
    if host == root {
        return concat(b"/", b"", out);
    }
    if has_prefix(host, root) {
        return concat(&host[root.len()..], b"", out);
    }
    let mut best: Option<usize> = None;
    for i in 0..(st.n_bindings as usize).min(st.bindings.len()) {
        let h = st.bindings[i].host.as_bytes();
        if has_prefix(host, h) && best.is_none_or(|b| st.bindings[b].host.len < h.len() as u16) {
            best = Some(i);
        }
    }
    if let Some(i) = best {
        let b = &st.bindings[i];
        return concat(b.guest.as_bytes(), &host[b.host.len as usize..], out);
    }
    if host == st.loader64.as_bytes()
        || host == st.loader32.as_bytes()
        || (!st.a32.as_bytes().is_empty() && host == st.a32.as_bytes())
    {
        return concat(st.exe.as_bytes(), b"", out);
    }
    concat(host, b"", out)
}

/// True for `/dev/loop<N>` and `/dev/block/loop<N>`.
pub fn is_loop_device(guest: &[u8]) -> bool {
    let Some(n) = guest
        .strip_prefix(b"/dev/block/loop")
        .or_else(|| guest.strip_prefix(b"/dev/loop"))
    else {
        return false;
    };
    !n.is_empty() && n.iter().all(u8::is_ascii_digit)
}

/// The module that the mount of a loop device on `guest` shows: the length
/// of `/apex/<name>` in `/apex/<name>@<version>`.
pub fn apex_module_len(guest: &[u8]) -> Option<usize> {
    let name = guest.strip_prefix(b"/apex/")?;
    let at = name.iter().position(|&c| c == b'@')?;
    (at > 0 && !name.contains(&b'/')).then_some(b"/apex/".len() + at)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::boxed::Box;
    use std::vec::Vec;

    fn norm(s: &str) -> (Vec<u8>, bool) {
        let mut out = [0u8; 4096];
        let n = normalize(s.as_bytes(), &mut out).unwrap();
        (out[..n.len].to_vec(), n.must_be_dir)
    }

    #[test]
    fn spec_vectors() {
        let cases: &[(&str, &str, bool)] = &[
            ("/", "/", false),
            ("//system///bin/", "/system/bin", true),
            ("/system/./bin/../lib64", "/system/lib64", false),
            ("/../../etc", "/etc", false),
            ("/a/b/../../..", "/", false),
            ("/a/.", "/a", true),
            ("/a/...", "/a/...", false),
        ];
        for (input, want, dir) in cases {
            let (got, d) = norm(input);
            assert_eq!(std::str::from_utf8(&got).unwrap(), *want, "input {input}");
            assert_eq!(d, *dir, "must_be_dir for {input}");
        }
    }

    #[test]
    fn more_vectors() {
        assert_eq!(norm("/a/b/..").0, b"/a");
        assert_eq!(norm("/a//b").0, b"/a/b");
        assert_eq!(norm("/.hidden/..x").0, b"/.hidden/..x");
        assert_eq!(norm("/a/b/../c/./d").0, b"/a/c/d");
    }

    #[test]
    fn too_long() {
        let mut s = std::string::String::new();
        while s.len() <= PATH_MAX {
            s.push_str("/abcdefghij");
        }
        let mut out = [0u8; 4096];
        assert_eq!(normalize(s.as_bytes(), &mut out), Err(ENAMETOOLONG));
        // Exactly PATH_MAX is accepted.
        let mut ok = std::string::String::from("/");
        ok.push_str(&"a".repeat(PATH_MAX - 1));
        assert_eq!(normalize(ok.as_bytes(), &mut out).unwrap().len, PATH_MAX);
    }

    fn state() -> Box<ProcState> {
        // SAFETY: ProcState is plain data; all-zero is a valid value.
        let mut st: Box<ProcState> = unsafe { Box::new_zeroed().assume_init() };
        st.root.set(b"/data/c/root");
        st.loader64.set(b"/data/app/lib/libnb_loader.so");
        st.exe.set(b"/system/bin/sh");
        let pairs: &[(&[u8], &[u8])] = &[
            (b"/proc", b"/proc"),
            (b"/dev/null", b"/dev/null"),
            (b"/sdcard", b"/data/c/shared"),
        ];
        for (i, (g, h)) in pairs.iter().enumerate() {
            st.bindings[i].guest.set(g);
            st.bindings[i].host.set(h);
        }
        st.n_bindings = pairs.len() as u32;
        st
    }

    fn host(st: &ProcState, g: &str) -> std::string::String {
        let mut out = [0u8; 4608];
        let n = to_host(st, g.as_bytes(), &mut out).unwrap();
        std::string::String::from_utf8(out[..n].to_vec()).unwrap()
    }

    fn guest(st: &ProcState, h: &str) -> std::string::String {
        let mut out = [0u8; 4608];
        let n = to_guest(st, h.as_bytes(), &mut out).unwrap();
        std::string::String::from_utf8(out[..n].to_vec()).unwrap()
    }

    #[test]
    fn bindings_forward() {
        let st = state();
        assert_eq!(host(&st, "/"), "/data/c/root");
        assert_eq!(host(&st, "/system/bin/sh"), "/data/c/root/system/bin/sh");
        assert_eq!(host(&st, "/proc"), "/proc");
        assert_eq!(host(&st, "/proc/1/maps"), "/proc/1/maps");
        assert_eq!(host(&st, "/procfs"), "/data/c/root/procfs");
        assert_eq!(host(&st, "/dev/null"), "/dev/null");
        assert_eq!(host(&st, "/dev/nullx"), "/data/c/root/dev/nullx");
        assert_eq!(host(&st, "/sdcard/a"), "/data/c/shared/a");
    }

    #[test]
    fn card_paths() {
        assert!(on_card(b"/sdcard/a"));
        assert!(on_card(b"/storage/emulated/0/A/b"));
        assert!(on_card(b"/data/media/0"));
        assert!(!on_card(b"/sdcard"));
        assert!(!on_card(b"/sdcard2/a"));
        assert!(!on_card(b"/data/data/x"));
    }

    #[test]
    fn names_ignoring_case() {
        let mut buf = Vec::new();
        for name in [&b"."[..], b"..", b"Folder", b"data.bin"] {
            let len = (19 + name.len() + 1).next_multiple_of(8);
            let start = buf.len();
            buf.resize(start + len, 0);
            buf[start + 16..start + 18].copy_from_slice(&(len as u16).to_ne_bytes());
            buf[start + 19..start + 19 + name.len()].copy_from_slice(name);
        }
        let mut out = *b"fOLDER";
        assert!(find_ignoring_case(&buf, b"fOLDER", &mut out));
        assert_eq!(&out, b"Folder");
        let mut out = [0u8; 8];
        assert!(find_ignoring_case(&buf, b"DATA.BIN", &mut out));
        assert_eq!(&out, b"data.bin");
        assert!(!find_ignoring_case(&buf, b"DATA.BIX", &mut out));
        assert!(!find_ignoring_case(&buf[..20], b"folder", &mut [0; 6]));
    }

    #[test]
    fn bindings_reverse() {
        let st = state();
        assert_eq!(guest(&st, "/data/c/root"), "/");
        assert_eq!(guest(&st, "/data/c/root/system"), "/system");
        assert_eq!(guest(&st, "/data/c/rootx"), "/data/c/rootx");
        assert_eq!(guest(&st, "/data/c/shared/a"), "/sdcard/a");
        assert_eq!(guest(&st, "/proc/self/fd/3"), "/proc/self/fd/3");
        assert_eq!(
            guest(&st, "/data/app/lib/libnb_loader.so"),
            "/system/bin/sh"
        );
        assert_eq!(guest(&st, "pipe:[1234]"), "pipe:[1234]");
    }

    #[test]
    fn loop_devices() {
        assert!(is_loop_device(b"/dev/block/loop12"));
        assert!(is_loop_device(b"/dev/loop0"));
        for no in [
            &b"/dev/loop-control"[..],
            b"/dev/block/loop",
            b"/dev/block/loop1p2",
        ] {
            assert!(!is_loop_device(no));
        }
    }

    #[test]
    fn apex_modules() {
        assert_eq!(
            apex_module_len(b"/apex/com.android.art@340090000"),
            Some(b"/apex/com.android.art".len())
        );
        for no in [
            &b"/apex/com.android.art"[..],
            b"/apex/@1",
            b"/apex/a@1/lib",
            b"/mnt/obb/a@1",
        ] {
            assert_eq!(apex_module_len(no), None);
        }
    }
}
