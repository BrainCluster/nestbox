//! `/dev/graphics/fb0` emulated with a memfd (card Z4).
//!
//! The guest's software gralloc opens the framebuffer device, asks for its
//! geometry, maps it and flips between two pages with `FBIOPUT_VSCREENINFO`.
//! Here the device is a memfd named `nb-fb0` holding two screens of RGBX
//! pixels plus one trailing page. The trailing page starts with an
//! `FbTrailer`: which screen is the front one and how many flips happened,
//! for whoever shows the picture.
//!
//! In a booted guest the memfd belongs to the supervisor, which also hands
//! it to the host app (`nb_abi::devipc`); every open gets the same one.
//! Without a supervisor each open creates a private one.
//!
//! The emulation keeps no state in the process: a descriptor is recognised
//! by the memfd's name.

use crate::sys;
use crate::sys::*;
use nb_abi::errno::*;
use nb_abi::nr;

use nb_abi::devipc::{Display, FB_BUFFERS as BUFFERS, FB_MEMFD_NAME, FB_TRAILER_LEN, FbTrailer};

/// The container's screen (card K8), set by `nb-run` for every process.
fn mode() -> Display {
    sys::st().display.or_default()
}

const LINK_PREFIX: &[u8] = b"/memfd:nb-fb0";

const FBIOGET_VSCREENINFO: u32 = 0x4600;
const FBIOPUT_VSCREENINFO: u32 = 0x4601;
const FBIOGET_FSCREENINFO: u32 = 0x4602;
const FBIOPAN_DISPLAY: u32 = 0x4606;
const FBIOBLANK: u32 = 0x4611;

/// The requests the seccomp filter traps for this device.
pub const IOCTLS: &[u32] = &[
    FBIOGET_VSCREENINFO,
    FBIOPUT_VSCREENINFO,
    FBIOGET_FSCREENINFO,
    FBIOPAN_DISPLAY,
    FBIOBLANK,
];

/// `struct fb_var_screeninfo`: 40 `u32` fields, the same on both ABIs.
const VAR_WORDS: usize = 40;
const VAR_YOFFSET: usize = 5;

/// `struct fb_fix_screeninfo` field offsets; `unsigned long` members make
/// the layout differ between the ABIs.
#[cfg(target_arch = "aarch64")]
mod fix {
    pub const SIZE: usize = 80;
    pub const SMEM_LEN: usize = 24;
    pub const VISUAL: usize = 36;
    pub const YPANSTEP: usize = 42;
    pub const LINE_LENGTH: usize = 48;
}
#[cfg(target_arch = "arm")]
mod fix {
    pub const SIZE: usize = 68;
    pub const SMEM_LEN: usize = 20;
    pub const VISUAL: usize = 32;
    pub const YPANSTEP: usize = 38;
    pub const LINE_LENGTH: usize = 44;
}
const FB_VISUAL_TRUECOLOR: u32 = 2;

/// `open("/dev/graphics/fb0")`.
pub fn open(flags: u32) -> isize {
    let shared = crate::dev::fetch_fb(flags);
    if shared >= 0 {
        return shared;
    }
    let f = if flags & O_CLOEXEC != 0 { 1usize } else { 0 };
    // SAFETY: valid NUL-terminated name.
    let fd = unsafe { sys!(nr::MEMFD_CREATE, FB_MEMFD_NAME.as_ptr(), f) };
    if fd < 0 {
        return fd;
    }
    // SAFETY: plain syscall on our new descriptor.
    let r = unsafe { sys::ftruncate(fd as i32, (mode().smem_len() + FB_TRAILER_LEN) as u64) };
    if r < 0 {
        // SAFETY: closing our own descriptor.
        unsafe { sys!(nr::CLOSE, fd) };
        return r;
    }
    fd
}

fn var_info(d: &Display, yoffset: u32) -> [u32; VAR_WORDS] {
    let mut v = [0u32; VAR_WORDS];
    v[0] = d.width; // xres
    v[1] = d.height; // yres
    v[2] = d.width; // xres_virtual
    v[3] = d.height * BUFFERS; // yres_virtual
    v[VAR_YOFFSET] = yoffset;
    v[6] = 32; // bits_per_pixel
    // red, green, blue, transp: {offset, length, msb_right}. Bytes in memory
    // are R, G, B, X.
    (v[8], v[9]) = (0, 8);
    (v[11], v[12]) = (8, 8);
    (v[14], v[15]) = (16, 8);
    (v[17], v[18]) = (24, 8);
    // Physical size in millimetres at the mode's density. The guest's
    // density comes from qemu.sf.lcd_density (nb-run); this agrees with it.
    v[22] = d.height * 254 / (d.dpi * 10); // height
    v[23] = d.width * 254 / (d.dpi * 10); // width
    // pixclock stays 0: the guest then assumes 60 Hz.
    v
}

const TRAILER_SIZE: usize = core::mem::size_of::<FbTrailer>();

fn trailer(d: &Display, fd: i32) -> FbTrailer {
    let mut t = FbTrailer::default();
    // SAFETY: valid buffer of TRAILER_SIZE bytes.
    unsafe {
        sys!(
            nr::PREAD64,
            fd,
            (&mut t as *mut FbTrailer).cast::<u8>(),
            TRAILER_SIZE,
            d.smem_len() as usize
        )
    };
    t
}

/// Records a page flip. Only surfaceflinger flips, so the read-modify-write
/// of the counter has no competitor.
fn set_front(d: &Display, fd: i32, y: u32) {
    let t = FbTrailer {
        yoffset: y,
        frames: trailer(d, fd).frames.wrapping_add(1),
    };
    // SAFETY: valid buffer of TRAILER_SIZE bytes.
    unsafe {
        sys!(
            nr::PWRITE64,
            fd,
            (&t as *const FbTrailer).cast::<u8>(),
            TRAILER_SIZE,
            d.smem_len() as usize
        )
    };
}

/// A trapped ioctl with a framebuffer request number.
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
    if req != FBIOBLANK && a[2] == 0 {
        return -(EFAULT as isize);
    }
    let d = mode();
    match req {
        FBIOGET_VSCREENINFO => {
            let v = var_info(&d, trailer(&d, fd).yoffset);
            // SAFETY: the guest passed a struct fb_var_screeninfo.
            unsafe { (a[2] as *mut [u32; VAR_WORDS]).write_unaligned(v) };
            0
        }
        FBIOPUT_VSCREENINFO | FBIOPAN_DISPLAY => {
            // Only the page flip is honoured; the mode is the container's.
            // SAFETY: as above.
            let y = unsafe { (a[2] as *const u32).add(VAR_YOFFSET).read_unaligned() };
            if y > d.height * (BUFFERS - 1) {
                return -(EINVAL as isize);
            }
            set_front(&d, fd, y);
            0
        }
        FBIOGET_FSCREENINFO => {
            let p = a[2] as *mut u8;
            // SAFETY: the guest passed a struct fb_fix_screeninfo.
            unsafe {
                core::ptr::write_bytes(p, 0, fix::SIZE);
                core::ptr::copy_nonoverlapping(b"nestbox".as_ptr(), p, 7);
                p.add(fix::SMEM_LEN)
                    .cast::<u32>()
                    .write_unaligned(d.smem_len());
                p.add(fix::VISUAL)
                    .cast::<u32>()
                    .write_unaligned(FB_VISUAL_TRUECOLOR);
                p.add(fix::YPANSTEP).cast::<u16>().write_unaligned(1);
                p.add(fix::LINE_LENGTH)
                    .cast::<u32>()
                    .write_unaligned(d.width * 4);
            }
            0
        }
        FBIOBLANK => 0,
        _ => -(EINVAL as isize),
    }
}
