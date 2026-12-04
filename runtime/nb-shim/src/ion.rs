//! `/dev/ion` emulated with memfds (card E11).
//!
//! Android 11's software codecs (Codec2, in the media.swcodec APEX) take
//! their buffers from ion, which an app may not open; system_server itself
//! starts one at boot, and crashed without it. Here the device is a memfd
//! named `nb-ion`, and each allocation a new memfd of the requested size in
//! place of the kernel's dma-buf: the codecs only map it and pass it on.
//!
//! The interface is the modern one (kernel 4.12 and later). libion tells
//! the two apart by the old `ION_IOC_FREE`, which the modern one lacks.

use crate::sys;
use crate::sys::*;
use nb_abi::errno::*;
use nb_abi::nr;

const MFD_CLOEXEC: usize = 1;
/// How the kernel shows the device's memfd in `/proc/<pid>/fd`.
const LINK_PREFIX: &[u8] = b"/memfd:nb-ion";

/// `_IOWR('I', 0, struct ion_allocation_data)`, 24 bytes in both ABIs.
const ALLOC: u32 = 0xc018_4900;
/// `_IOWR('I', 8, struct ion_heap_query)`.
const HEAP_QUERY: u32 = 0xc018_4908;
/// The old interface's requests: `ION_IOC_FREE`, the old `ION_IOC_ALLOC`
/// (64-bit and 32-bit `size_t`), `ION_IOC_MAP`, `ION_IOC_SHARE`, and
/// `ION_IOC_ABI_VERSION` (modular heaps): none exists here.
const NOT_HERE: &[u32] = &[
    0xc004_4901,
    0xc020_4900,
    0xc014_4900,
    0xc008_4902,
    0xc008_4904,
    0x8004_4909,
];

pub const IOCTLS: &[u32] = &[
    ALLOC,
    HEAP_QUERY,
    0xc004_4901,
    0xc020_4900,
    0xc014_4900,
    0xc008_4902,
    0xc008_4904,
    0x8004_4909,
];

/// The one heap: the system heap (`ION_HEAP_TYPE_SYSTEM`, id 25 as in the
/// common kernels).
const HEAP_TYPE_SYSTEM: u32 = 0;
const HEAP_ID_SYSTEM: u32 = 25;

/// The guest paths that name the device.
pub fn is_device(guest: &[u8]) -> bool {
    guest == b"/dev/ion"
}

/// `open("/dev/ion")`.
pub fn open(flags: u32) -> isize {
    let f = if flags & O_CLOEXEC != 0 {
        MFD_CLOEXEC
    } else {
        0
    };
    // SAFETY: valid NUL-terminated name.
    unsafe { sys!(nr::MEMFD_CREATE, c"nb-ion".as_ptr(), f) }
}

/// `struct ion_allocation_data`.
#[repr(C)]
struct Alloc {
    len: u64,
    heap_id_mask: u32,
    flags: u32,
    fd: u32,
    unused: u32,
}

/// `struct ion_heap_query`.
#[repr(C)]
struct HeapQuery {
    cnt: u32,
    reserved0: u32,
    heaps: u64,
    reserved1: u32,
    reserved2: u32,
}

/// `struct ion_heap_data`.
#[repr(C)]
struct HeapData {
    name: [u8; 32],
    kind: u32,
    heap_id: u32,
    reserved: [u32; 3],
}

/// A trapped ioctl with an ion request number.
///
/// # Safety
/// `a` holds the guest's `ioctl` arguments.
pub unsafe fn ioctl(a: &[usize; 6]) -> isize {
    let fd = a[0] as i32;
    if !crate::ashmem::is_memfd(fd, LINK_PREFIX) {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(nr::IOCTL as usize, a) };
    }
    let req = a[1] as u32;
    if NOT_HERE.contains(&req) {
        return -(ENOTTY as isize);
    }
    if a[2] == 0 {
        return -(EFAULT as isize);
    }
    match req {
        ALLOC => {
            // SAFETY: the guest passed the request's structure.
            let d = unsafe { &mut *(a[2] as *mut Alloc) };
            if d.len == 0 {
                return -(EINVAL as isize);
            }
            // As the kernel's dma-buf descriptors: close-on-exec.
            // SAFETY: valid NUL-terminated name.
            let buf = unsafe { sys!(nr::MEMFD_CREATE, c"nb-ionbuf".as_ptr(), MFD_CLOEXEC) };
            if buf < 0 {
                return buf;
            }
            // SAFETY: plain syscalls on our new descriptor.
            let r = unsafe { sys::ftruncate(buf as i32, d.len) };
            if r < 0 {
                // SAFETY: closing our own descriptor.
                unsafe { sys!(nr::CLOSE, buf) };
                return r;
            }
            d.fd = buf as u32;
            0
        }
        HEAP_QUERY => {
            // SAFETY: the guest passed the request's structure.
            let q = unsafe { &mut *(a[2] as *mut HeapQuery) };
            if q.heaps == 0 {
                q.cnt = 1;
                return 0;
            }
            if q.cnt == 0 {
                return 0;
            }
            let mut h = HeapData {
                name: [0; 32],
                kind: HEAP_TYPE_SYSTEM,
                heap_id: HEAP_ID_SYSTEM,
                reserved: [0; 3],
            };
            h.name[..6].copy_from_slice(b"system");
            // SAFETY: the guest's buffer holds `cnt` (at least one) entries.
            unsafe { (q.heaps as usize as *mut HeapData).write_unaligned(h) };
            q.cnt = 1;
            0
        }
        _ => -(EINVAL as isize),
    }
}
