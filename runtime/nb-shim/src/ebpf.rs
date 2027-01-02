//! The `bpf` system call, answered without the kernel (card E11).
//!
//! An app may not use the kernel's BPF, and Nestbox loads no programs
//! (bpfloader finds none). Android 12's `netd` still opens the maps and
//! programs it expects under `/sys/fs/bpf`, and exits when it cannot; its
//! restart takes the zygote with it. Here every pinned object exists: its
//! fd is a memfd named `nb-bpf`. Maps are always empty: an update succeeds
//! and is forgotten, a lookup, a delete and a key walk find nothing.
//! Attaching a program succeeds and does nothing. The guest then runs as
//! on a device whose maps hold no rules and no counts. Anything else is
//! refused as the sandbox refuses it.
//!
//! Android 13's users also check a map's key and value sizes
//! (`BPF_OBJ_GET_INFO_BY_FD`) and abort when they differ. The supervisor
//! writes each map's `struct bpf_map_info`, from the image's BPF objects, to
//! `<run>/bpf/<path below /sys/fs/bpf>` (nb-supervisor `bpfmaps.rs`); such a
//! map's descriptor is that file, and the info query reads it. Programs and
//! other paths keep the empty memfd, whose info is empty.
//!
//! An array map, as in the kernel, has every index below its size: a lookup
//! there reads zeros and a key walk visits them all (Android 13's
//! system_server reads netd's configuration map and complained on every
//! poll when it was missing). Its entries cannot be deleted.

use crate::sys;
use crate::sys::*;
use nb_abi::errno::*;
use nb_abi::nr;

const MFD_CLOEXEC: usize = 1;

const MAP_LOOKUP_ELEM: usize = 1;
const MAP_UPDATE_ELEM: usize = 2;
const MAP_DELETE_ELEM: usize = 3;
const MAP_GET_NEXT_KEY: usize = 4;
const OBJ_PIN: usize = 6;
const OBJ_GET: usize = 7;
const PROG_ATTACH: usize = 8;
const PROG_DETACH: usize = 9;
const OBJ_GET_INFO_BY_FD: usize = 15;
const PROG_QUERY: usize = 16;

/// Where pinned objects live.
const BPF_FS: &[u8] = b"/sys/fs/bpf/";

/// The parts of a map record the array rules need.
struct ArrayInfo {
    value_size: u32,
    max_entries: u32,
}

/// `BPF_MAP_TYPE_ARRAY`.
const MAP_TYPE_ARRAY: u32 = 2;

/// The record behind `fd` when it is an array map's.
fn array_info(fd: u32) -> Option<ArrayInfo> {
    let mut b = [0u8; 20];
    // SAFETY: a guest descriptor; reads into a local buffer.
    let n = unsafe {
        if sys!(nr::LSEEK, fd, 0usize, 0usize) < 0 {
            return None;
        }
        sys!(nr::READ, fd, b.as_mut_ptr(), b.len())
    };
    let w = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    (n == 20 && w(0) == MAP_TYPE_ARRAY && w(8) == 4).then(|| ArrayInfo {
        value_size: w(12),
        max_entries: w(16),
    })
}

/// Most bytes of a map record the info query returns.
const INFO_MAX: usize = 80;

/// The supervisor's record of the map pinned at `/sys/fs/bpf/<rest>`, or a
/// negative errno. Open for writing too: Android 15's users lock the maps
/// they write (`F_OFD_SETLK`), and netd aborts at its start unless a second
/// lock on a map is refused. Between opens of one record the kernel does that.
fn record(rest: &[u8]) -> isize {
    const SUB: &[u8] = b"/bpf/";
    let dir = st().sock_dir.as_bytes();
    let mut buf = [0u8; nb_abi::PATH_MAX + 1];
    let n = dir.len() + SUB.len() + rest.len();
    if dir.is_empty() || n >= buf.len() || rest.windows(2).any(|w| w == b"..") {
        return -(ENOENT as isize);
    }
    buf[..dir.len()].copy_from_slice(dir);
    buf[dir.len()..dir.len() + SUB.len()].copy_from_slice(SUB);
    buf[dir.len() + SUB.len()..n].copy_from_slice(rest);
    // SAFETY: valid NUL-terminated host path.
    unsafe {
        sys!(
            nr::OPENAT,
            AT_FDCWD,
            buf.as_ptr(),
            (O_RDWR | O_CLOEXEC) as usize,
            0usize
        )
    }
}

/// `bpf(cmd, attr, size)`.
///
/// # Safety
/// `a` holds the guest's arguments; `attr` points to `size` readable bytes.
pub unsafe fn bpf(a: &[usize; 6]) -> isize {
    match a[0] {
        MAP_UPDATE_ELEM | PROG_ATTACH | PROG_DETACH => 0,
        MAP_LOOKUP_ELEM | MAP_DELETE_ELEM | MAP_GET_NEXT_KEY => {
            // union bpf_attr: { __u32 map_fd; __aligned_u64 key; __aligned_u64
            // value or next_key; __u64 flags; }
            if a[1] == 0 || a[2] < 24 {
                return -(EINVAL as isize);
            }
            let attr = a[1] as *const u8;
            // SAFETY: the caller's attribute block holds at least 24 bytes.
            let (fd, key, val) = unsafe {
                (
                    core::ptr::read_unaligned(attr as *const u32),
                    core::ptr::read_unaligned(attr.add(8) as *const u64) as *const u32,
                    core::ptr::read_unaligned(attr.add(16) as *const u64) as *mut u8,
                )
            };
            let Some(m) = array_info(fd) else {
                return -(ENOENT as isize);
            };
            // SAFETY: the guest's key (4 bytes for an array) when not null.
            let k = (!key.is_null()).then(|| unsafe { core::ptr::read_unaligned(key) });
            match a[0] {
                MAP_DELETE_ELEM => -(EINVAL as isize),
                MAP_LOOKUP_ELEM => match k {
                    Some(k) if k < m.max_entries && !val.is_null() => {
                        // SAFETY: the guest's value buffer of the map's value size.
                        unsafe { core::ptr::write_bytes(val, 0, m.value_size as usize) };
                        0
                    }
                    _ => -(ENOENT as isize),
                },
                _ => {
                    let next = match k {
                        Some(k) if k < m.max_entries => k + 1,
                        _ => 0,
                    };
                    if next >= m.max_entries || val.is_null() {
                        return -(ENOENT as isize);
                    }
                    // SAFETY: the guest's next-key buffer (4 bytes).
                    unsafe { core::ptr::write_unaligned(val as *mut u32, next) };
                    0
                }
            }
        }
        OBJ_GET => {
            // union bpf_attr: { __aligned_u64 pathname; __u32 bpf_fd; __u32 file_flags; }
            if a[1] == 0 || a[2] < 8 {
                return -(EINVAL as isize);
            }
            // SAFETY: the caller's attribute block holds at least 8 bytes.
            let path = unsafe { core::ptr::read_unaligned(a[1] as *const u64) } as *const u8;
            if path.is_null() {
                return -(EFAULT as isize);
            }
            // SAFETY: a guest string; only pages found readable are scanned.
            let n = match unsafe { guest_strnlen(path, nb_abi::PATH_MAX + 1) } {
                Ok(n) => n,
                Err(StrErr::Fault) => return -(EFAULT as isize),
                Err(StrErr::TooLong) => return -(ENAMETOOLONG as isize),
            };
            // SAFETY: n bytes were just read.
            let p = unsafe { core::slice::from_raw_parts(path, n) };
            if !p.starts_with(BPF_FS) || p.len() == BPF_FS.len() {
                return -(ENOENT as isize);
            }
            let rest = &p[BPF_FS.len()..];
            let fd = record(rest);
            if fd >= 0 {
                return fd;
            }
            // SAFETY: valid NUL-terminated name.
            unsafe { sys!(nr::MEMFD_CREATE, c"nb-bpf".as_ptr(), MFD_CLOEXEC) }
        }
        OBJ_GET_INFO_BY_FD => {
            // union bpf_attr: { __u32 bpf_fd; __u32 info_len; __aligned_u64 info; }
            if a[1] == 0 || a[2] < 16 {
                return -(EINVAL as isize);
            }
            let attr = a[1] as *mut u8;
            // SAFETY: the caller's attribute block holds at least 16 bytes.
            let (fd, len, info) = unsafe {
                (
                    core::ptr::read_unaligned(attr as *const u32),
                    core::ptr::read_unaligned(attr.add(4) as *const u32),
                    core::ptr::read_unaligned(attr.add(8) as *const u64),
                )
            };
            // SAFETY: the guest's buffer of `len` bytes; reads at most that.
            let n = unsafe {
                let r = sys!(nr::LSEEK, fd, 0usize, 0usize);
                if r < 0 {
                    return r;
                }
                sys!(nr::READ, fd, info as usize, (len as usize).min(INFO_MAX))
            };
            if n < 0 {
                return n;
            }
            // SAFETY: as above.
            unsafe { core::ptr::write_unaligned(attr.add(4) as *mut u32, n as u32) };
            0
        }
        PROG_QUERY => {
            // Android 14's netd aborts unless the program it just attached
            // is there. union bpf_attr: { __u32 target_fd, attach_type,
            // query_flags, attach_flags; __aligned_u64 prog_ids; __u32
            // prog_cnt; }
            if a[1] == 0 || a[2] < 28 {
                return -(EINVAL as isize);
            }
            let attr = a[1] as *mut u8;
            // SAFETY: the caller's attribute block holds at least 28 bytes,
            // and `ids` has room for `room` numbers.
            unsafe {
                let ids = core::ptr::read_unaligned(attr.add(16) as *const u64) as *mut u32;
                let room = core::ptr::read_unaligned(attr.add(24) as *const u32);
                if !ids.is_null() && room > 0 {
                    core::ptr::write_unaligned(ids, 1);
                }
                core::ptr::write_unaligned(attr.add(24) as *mut u32, 1);
            }
            0
        }
        // Nothing is pinned by the guest itself: its objects could not exist.
        OBJ_PIN => -(EPERM as isize),
        _ => -(EPERM as isize),
    }
}
