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

/// Where pinned objects live.
const BPF_FS: &[u8] = b"/sys/fs/bpf/";

/// `bpf(cmd, attr, size)`.
///
/// # Safety
/// `a` holds the guest's arguments; `attr` points to `size` readable bytes.
pub unsafe fn bpf(a: &[usize; 6]) -> isize {
    match a[0] {
        MAP_UPDATE_ELEM | PROG_ATTACH | PROG_DETACH => 0,
        MAP_LOOKUP_ELEM | MAP_DELETE_ELEM | MAP_GET_NEXT_KEY => -(ENOENT as isize),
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
            // SAFETY: a guest string, bounded scan.
            let Some(n) = (unsafe { strnlen(path, nb_abi::PATH_MAX + 1) }) else {
                return -(ENAMETOOLONG as isize);
            };
            // SAFETY: n bytes were just read.
            let p = unsafe { core::slice::from_raw_parts(path, n) };
            if !p.starts_with(BPF_FS) || p.len() == BPF_FS.len() {
                return -(ENOENT as isize);
            }
            // SAFETY: valid NUL-terminated name.
            unsafe { sys!(nr::MEMFD_CREATE, c"nb-bpf".as_ptr(), MFD_CLOEXEC) }
        }
        // Nothing is pinned by the guest itself: its objects could not exist.
        OBJ_PIN => -(EPERM as isize),
        _ => -(EPERM as isize),
    }
}
