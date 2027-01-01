//! Loop devices for apexd (card E11, Android 14).
//!
//! Android 14 no longer takes flattened APEX modules: apexd mounts each
//! `.apex` file through a loop device, which an app has not. `nb.py rootfs
//! fetch` unpacks every module to `/apex/<name>`, so nothing has to be read
//! from a loop device: here `/dev/loop-control` and the devices are memfds
//! that accept what apexd asks of them, and the mount of a device on
//! `/apex/<name>@<version>` makes that a mount point of the unpacked module
//! (`fs::mount`). apexd then compares the manifest in it with the file's, so
//! a module other than the unpacked one (an update) is refused.
//!
//! Only with `PROFILE_APEXD`: to vold, which mounts old apps' OBB images
//! that way, the devices must look absent rather than work halfway.

use crate::sys;
use crate::sys::*;
use core::sync::atomic::{AtomicU32, Ordering};
use nb_abi::errno::*;
use nb_abi::nr;

const MFD_CLOEXEC: usize = 1;
/// How the kernel shows the memfds in `/proc/<pid>/fd`.
const LINK_PREFIX: &[u8] = b"/memfd:nb-loop";

const SET_FD: u32 = 0x4c00;
const CLR_FD: u32 = 0x4c01;
const SET_STATUS64: u32 = 0x4c04;
const GET_STATUS64: u32 = 0x4c05;
const SET_DIRECT_IO: u32 = 0x4c08;
const SET_BLOCK_SIZE: u32 = 0x4c09;
const CONFIGURE: u32 = 0x4c0a;
const CTL_ADD: u32 = 0x4c80;
const CTL_REMOVE: u32 = 0x4c81;
const CTL_GET_FREE: u32 = 0x4c82;

pub const IOCTLS: &[u32] = &[
    SET_FD,
    CLR_FD,
    SET_STATUS64,
    GET_STATUS64,
    SET_DIRECT_IO,
    SET_BLOCK_SIZE,
    CONFIGURE,
    CTL_ADD,
    CTL_REMOVE,
    CTL_GET_FREE,
];

/// The next device `LOOP_CTL_GET_FREE` names. apexd requires a device of its
/// own for each module; only it opens them, so a count per process will do.
static NEXT: AtomicU32 = AtomicU32::new(0);

/// The guest paths that name a device here.
pub fn is_device(guest: &[u8]) -> bool {
    guest == b"/dev/loop-control" || crate::path::is_loop_device(guest)
}

/// Opens a device.
pub fn open(flags: u32) -> isize {
    let f = if flags & O_CLOEXEC != 0 {
        MFD_CLOEXEC
    } else {
        0
    };
    // SAFETY: valid NUL-terminated name.
    unsafe { sys!(nr::MEMFD_CREATE, c"nb-loop".as_ptr(), f) }
}

/// A trapped ioctl with a loop device's request number.
///
/// # Safety
/// `a` holds the guest's `ioctl` arguments.
pub unsafe fn ioctl(a: &[usize; 6]) -> isize {
    if !crate::ashmem::is_memfd(a[0] as i32, LINK_PREFIX) {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(nr::IOCTL as usize, a) };
    }
    match a[1] as u32 {
        // Every device is there already; apexd then looks for
        // /sys/block/loop<N>/loop, which one in use would have.
        CTL_ADD => -(EEXIST as isize),
        CTL_GET_FREE => NEXT.fetch_add(1, Ordering::Relaxed) as isize,
        // Not in use.
        GET_STATUS64 => -(ENXIO as isize),
        CONFIGURE => {
            if a[2] == 0 {
                return -(EFAULT as isize);
            }
            // `struct loop_config` starts with the file's descriptor. apexd
            // finds out with -1 whether the request exists.
            // SAFETY: the guest passed the request's structure.
            let fd = unsafe { (a[2] as *const i32).read_unaligned() };
            if fd < 0 { -(EBADF as isize) } else { 0 }
        }
        _ => 0,
    }
}
