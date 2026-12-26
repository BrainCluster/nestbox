//! `/dev/ashmem` emulated with memfds (card D2).
//!
//! Opening the device creates a memfd named `nb-ashmem`. Everything ashmem
//! keeps per region lives in that file itself (its size, and as a seal that
//! it is read-only) or is not needed (name, pinning, the rest of the
//! protection mask), so the emulation is stateless: a region
//! passed to another process over a socket or binder keeps working there,
//! and is recognised by the memfd's name.

use crate::sys;
use crate::sys::*;
use nb_abi::errno::*;
use nb_abi::nr;

const MFD_CLOEXEC: usize = 1;
const MFD_ALLOW_SEALING: usize = 2;
const F_ADD_SEALS: usize = 1033;
const F_GET_SEALS: usize = 1034;
/// No new writable mappings, as for a region whose mask lacks `PROT_WRITE`;
/// those there are stay (Linux 5.1, and Android's 4.19).
const F_SEAL_FUTURE_WRITE: usize = 0x10;
/// Marks a read-only region where the kernel lacks the one above. A region
/// does not grow after it was mapped.
const F_SEAL_GROW: usize = 0x4;
/// How the kernel shows such a memfd in `/proc/<pid>/fd`.
const LINK_PREFIX: &[u8] = b"/memfd:nb-ashmem";
/// The device number `fstat` reports for a region (misc major, fixed minor).
/// libcutils only checks that it is a character device and the same for all.
pub const RDEV: u64 = (10 << 8) | 61;

/// Request numbers (`_IOC_NR`) of the ashmem ioctls.
const SET_NAME: u32 = 1;
const GET_NAME: u32 = 2;
const SET_SIZE: u32 = 3;
const GET_SIZE: u32 = 4;
const SET_PROT_MASK: u32 = 5;
const GET_PROT_MASK: u32 = 6;
const PIN: u32 = 7;
const UNPIN: u32 = 8;
const GET_PIN_STATUS: u32 = 9;
const PURGE_ALL_CACHES: u32 = 10;

/// Every ashmem request, in both the 64-bit and the 32-bit encoding (the
/// size of `size_t` is part of the number).
pub const IOCTLS: &[u32] = &[
    0x4100_7701,
    0x8100_7702,
    0x4008_7703,
    0x4004_7703,
    0x0000_7704,
    0x4008_7705,
    0x4004_7705,
    0x0000_7706,
    0x4008_7707,
    0x4008_7708,
    0x0000_7709,
    0x0000_770a,
];

/// `open("/dev/ashmem")`.
pub fn open(flags: u32) -> isize {
    let f = if flags & O_CLOEXEC != 0 {
        MFD_CLOEXEC | MFD_ALLOW_SEALING
    } else {
        MFD_ALLOW_SEALING
    };
    // SAFETY: valid NUL-terminated name.
    unsafe { sys!(nr::MEMFD_CREATE, c"nb-ashmem".as_ptr(), f) }
}

/// True if `fd` is a region created by [`open`], in this or another process.
pub fn is_region(fd: i32) -> bool {
    is_memfd(fd, LINK_PREFIX)
}

/// True if `fd` is a memfd whose `/proc/self/fd` link starts with `prefix`.
pub fn is_memfd(fd: i32, prefix_wanted: &[u8]) -> bool {
    if fd < 0 {
        return false;
    }
    let mut path = [0u8; 40];
    let prefix = b"/proc/self/fd/";
    let mut d = [0u8; 20];
    let digits = fmt_dec(fd as u64, &mut d);
    path[..prefix.len()].copy_from_slice(prefix);
    path[prefix.len()..prefix.len() + digits.len()].copy_from_slice(digits);
    let mut link = [0u8; 64];
    // SAFETY: NUL-terminated path, valid output buffer.
    let n = unsafe {
        sys!(
            nr::READLINKAT,
            AT_FDCWD,
            path.as_ptr(),
            link.as_mut_ptr(),
            link.len()
        )
    };
    n >= prefix_wanted.len() as isize && link.starts_with(prefix_wanted)
}

pub(crate) fn size_of(fd: i32) -> isize {
    #[cfg(target_arch = "aarch64")]
    const NR_FSTAT: u32 = nr::FSTAT;
    #[cfg(target_arch = "arm")]
    const NR_FSTAT: u32 = nr::FSTAT64;
    let mut sb = [0u64; 32];
    // SAFETY: valid buffer, large enough for either stat layout.
    let r = unsafe { sys!(NR_FSTAT, fd, sb.as_mut_ptr()) };
    // st_size is at offset 48 in both layouts.
    if r == 0 { sb[6] as isize } else { r }
}

/// True if the region's protection mask was set without `PROT_WRITE`.
fn is_read_only(fd: i32) -> bool {
    // SAFETY: fcntl on the guest's descriptor reads its seals.
    let seals = unsafe { sys!(nr::FCNTL64, fd, F_GET_SEALS) };
    seals > 0 && seals as usize & (F_SEAL_FUTURE_WRITE | F_SEAL_GROW) != 0
}

/// `ASHMEM_SET_PROT_MASK`: bits can be taken away, not given back. Only
/// `PROT_WRITE` is kept track of. Chromium (WebView) makes a region
/// read-only, asks for the mask in the process that gets it, and aborts when
/// that still has `PROT_WRITE`.
fn set_prot_mask(fd: i32, prot: usize) -> isize {
    if prot & PROT_WRITE != 0 {
        return if is_read_only(fd) {
            -(EINVAL as isize)
        } else {
            0
        };
    }
    for seal in [F_SEAL_FUTURE_WRITE, F_SEAL_GROW] {
        // SAFETY: fcntl on the guest's descriptor seals a file of ours.
        if unsafe { sys!(nr::FCNTL64, fd, F_ADD_SEALS, seal) } == 0 {
            break;
        }
    }
    0
}

/// Whether a trapped `mmap` asks for a writable private mapping of a
/// read-only region. The seal does not cover private ones; ashmem refuses
/// them as well, and the Chromium of Android 11 maps a region so to see
/// whether it is read-only.
pub fn refuses_map(a: &[usize; 6]) -> bool {
    a[2] & PROT_WRITE != 0
        && a[3] & (MAP_PRIVATE | MAP_ANONYMOUS) == MAP_PRIVATE
        && is_region(a[4] as i32)
        && is_read_only(a[4] as i32)
}

/// A trapped ioctl with an ashmem request number.
///
/// # Safety
/// `a` holds the guest's `ioctl` arguments.
pub unsafe fn ioctl(a: &[usize; 6]) -> isize {
    let fd = a[0] as i32;
    if !is_region(fd) {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(nr::IOCTL as usize, a) };
    }
    match a[1] as u32 & 0xff {
        SET_NAME | UNPIN | PURGE_ALL_CACHES => 0,
        GET_NAME => {
            if a[2] == 0 {
                return -(EFAULT as isize);
            }
            // SAFETY: the guest passed a 256-byte buffer.
            unsafe { *(a[2] as *mut u8) = 0 };
            0
        }
        // The size is the argument itself, not a pointer to it.
        // SAFETY: plain syscall on the guest's descriptor.
        SET_SIZE => unsafe { sys::ftruncate(fd, a[2] as u64) },
        GET_SIZE => size_of(fd),
        SET_PROT_MASK => set_prot_mask(fd, a[2]),
        GET_PROT_MASK if is_read_only(fd) => PROT_READ as isize,
        GET_PROT_MASK => (PROT_READ | PROT_WRITE | PROT_EXEC) as isize,
        // Nothing is ever purged: ASHMEM_NOT_PURGED, ASHMEM_IS_PINNED.
        PIN => 0,
        GET_PIN_STATUS => 1,
        _ => -(EINVAL as isize),
    }
}
