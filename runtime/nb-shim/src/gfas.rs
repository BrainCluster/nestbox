//! `/dev/goldfish_address_space` emulated with memfds (card E11).
//!
//! On the emulator the device hands out blocks of memory shared with the
//! host. Android 11's ranchu gralloc takes every graphics buffer from it
//! through its "host memory allocator" subdevice: it opens the device,
//! allocates a block, maps the descriptor at the block's offset, and passes
//! the descriptor on in the buffer's handle; other processes map it at the
//! same offset. The host never reads the memory itself here (the renderer
//! does not offer the features that would make it), so a memfd is enough.
//!
//! As with ashmem (`ashmem.rs`) nothing is kept per descriptor: the memfd's
//! size is the end of the last block, so a descriptor works the same in
//! every process it reaches, recognised by the memfd's name. A freed block
//! is not given back until the descriptor is closed; the gralloc opens one
//! descriptor per buffer.

use crate::sys;
use crate::sys::*;
use nb_abi::errno::*;
use nb_abi::nr;

const MFD_CLOEXEC: usize = 1;
/// How the kernel shows such a memfd in `/proc/<pid>/fd`.
const LINK_PREFIX: &[u8] = b"/memfd:nb-gfas";
const PAGE: u64 = 4096;
/// The "guest physical" address of offset 0. The gralloc only subtracts
/// one address from another.
const PHYS_BASE: u64 = 0x1_0000_0000;

/// `_IOWR('G', n, size)` requests, as the guest's libraries encode them.
const ALLOCATE_BLOCK: u32 = 0xc018_470a;
const DEALLOCATE_BLOCK: u32 = 0xc008_470b;
const PING: u32 = 0xc028_470c;
const CLAIM_SHARED: u32 = 0xc010_470d;
const UNCLAIM_SHARED: u32 = 0xc008_470e;

pub const IOCTLS: &[u32] = &[
    ALLOCATE_BLOCK,
    DEALLOCATE_BLOCK,
    PING,
    CLAIM_SHARED,
    UNCLAIM_SHARED,
];

/// The guest paths that name the device.
pub fn is_device(guest: &[u8]) -> bool {
    guest == b"/dev/goldfish_address_space"
}

/// `open("/dev/goldfish_address_space")`.
pub fn open(flags: u32) -> isize {
    let f = if flags & O_CLOEXEC != 0 {
        MFD_CLOEXEC
    } else {
        0
    };
    // SAFETY: valid NUL-terminated name.
    unsafe { sys!(nr::MEMFD_CREATE, c"nb-gfas".as_ptr(), f) }
}

/// `struct goldfish_address_space_allocate_block`.
#[repr(C)]
struct Allocate {
    size: u64,
    offset: u64,
    phys_addr: u64,
}

/// `struct goldfish_address_space_ping` (40 bytes).
#[repr(C)]
struct Ping {
    offset: u64,
    size: u64,
    metadata: u64,
    version: u32,
    wait_fd: u32,
    wait_flags: u32,
    direction: u32,
}

/// A trapped ioctl with an address-space request number.
///
/// # Safety
/// `a` holds the guest's `ioctl` arguments.
pub unsafe fn ioctl(a: &[usize; 6]) -> isize {
    let fd = a[0] as i32;
    if !crate::ashmem::is_memfd(fd, LINK_PREFIX) {
        // SAFETY: the guest's own call, unchanged.
        return unsafe { raw(nr::IOCTL as usize, a) };
    }
    if a[2] == 0 {
        return -(EFAULT as isize);
    }
    match a[1] as u32 {
        ALLOCATE_BLOCK => {
            // SAFETY: the guest passed the request's structure.
            let req = unsafe { &mut *(a[2] as *mut Allocate) };
            if req.size == 0 {
                return -(EINVAL as isize);
            }
            let size = (req.size + PAGE - 1) & !(PAGE - 1);
            let end = crate::ashmem::size_of(fd);
            if end < 0 {
                return end;
            }
            // Offset 0 stays unused, as on the emulator.
            let offset = ((end as u64 + PAGE - 1) & !(PAGE - 1)).max(PAGE);
            // SAFETY: plain syscall on the guest's descriptor.
            let r = unsafe { sys::ftruncate(fd, offset + size) };
            if r < 0 {
                return r;
            }
            req.offset = offset;
            req.phys_addr = PHYS_BASE + offset;
            0
        }
        // The ping is the guest's message to the host side of a subdevice:
        // choosing one, then allocating or freeing host memory for a block.
        // Every one of them succeeds (metadata 0).
        PING => {
            // SAFETY: the guest passed the request's structure.
            let req = unsafe { &mut *(a[2] as *mut Ping) };
            req.metadata = 0;
            0
        }
        DEALLOCATE_BLOCK | CLAIM_SHARED | UNCLAIM_SHARED => 0,
        _ => -(EINVAL as isize),
    }
}
