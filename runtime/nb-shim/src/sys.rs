//! Raw system calls and small helpers. Everything here executes inside the
//! zone, so the seccomp filter never traps it.

use core::arch::asm;
use nb_abi::{ProcState, STATE_OFFSET, ZONE_BASE, nr};

/// Performs syscall `n` with six arguments; returns the kernel's raw result
/// (negative errno on failure).
///
/// # Safety
/// The caller must uphold the kernel's contract for the syscall.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub unsafe fn raw(n: usize, a: &[usize; 6]) -> isize {
    let ret: isize;
    // SAFETY: Linux arm64 syscall convention; only x0 is written.
    unsafe {
        asm!("svc 0", in("x8") n, inlateout("x0") a[0] => ret, in("x1") a[1], in("x2") a[2],
             in("x3") a[3], in("x4") a[4], in("x5") a[5], options(nostack));
    }
    ret
}

/// Performs syscall `n` with six arguments; returns the kernel's raw result
/// (negative errno on failure).
///
/// # Safety
/// The caller must uphold the kernel's contract for the syscall.
#[cfg(target_arch = "arm")]
#[inline(always)]
pub unsafe fn raw(n: usize, a: &[usize; 6]) -> isize {
    let ret: isize;
    // SAFETY: Linux EABI convention. r7 is the Thumb frame pointer and cannot
    // be named as an operand, so it is saved and restored by hand.
    unsafe {
        asm!("push {{r7}}", "mov r7, {n}", "svc 0", "pop {{r7}}",
             n = in(reg) n, inlateout("r0") a[0] => ret, in("r1") a[1], in("r2") a[2],
             in("r3") a[3], in("r4") a[4], in("r5") a[5]);
    }
    ret
}

/// `sys!(NR, a, b, ...)`: raw syscall with up to six arguments cast to `usize`.
#[macro_export]
macro_rules! sys {
    ($n:expr $(, $a:expr)* $(,)?) => {{
        #[allow(unused_mut)]
        let mut args = [0usize; 6];
        #[allow(unused_mut, unused_assignments)]
        let mut _i = 0;
        $( args[_i] = $a as usize; _i += 1; )*
        $crate::sys::raw($n as usize, &args)
    }};
}

pub const AT_FDCWD: i32 = -100;
pub const AT_SYMLINK_NOFOLLOW: u32 = 0x100;
pub const AT_REMOVEDIR: u32 = 0x200;
pub const AT_SYMLINK_FOLLOW: u32 = 0x400;
pub const AT_EMPTY_PATH: u32 = 0x1000;

pub const O_RDONLY: u32 = 0;
pub const O_RDWR: u32 = 2;
pub const O_CREAT: u32 = 0o100;
pub const O_EXCL: u32 = 0o200;
pub const O_APPEND: u32 = 0o2000;
pub const O_DIRECTORY: u32 = 0o40000; // ARM value
pub const O_NOFOLLOW: u32 = 0o100000; // ARM value
pub const O_CLOEXEC: u32 = 0o2000000;
pub const O_TMPFILE_BIT: u32 = 0o20000000;

pub const S_IFMT: u32 = 0o170000;
pub const S_IFSOCK: u32 = 0o140000;
pub const S_IFLNK: u32 = 0o120000;
pub const S_IFREG: u32 = 0o100000;
pub const S_IFBLK: u32 = 0o060000;
pub const S_IFDIR: u32 = 0o040000;
pub const S_IFCHR: u32 = 0o020000;
pub const S_IFIFO: u32 = 0o010000;

pub const PROT_NONE: usize = 0;
pub const PROT_READ: usize = 1;
pub const PROT_WRITE: usize = 2;
pub const PROT_EXEC: usize = 4;
pub const MAP_SHARED: usize = 0x01;
pub const MAP_PRIVATE: usize = 0x02;
pub const MAP_FIXED: usize = 0x10;
pub const MAP_ANONYMOUS: usize = 0x20;
pub const MAP_NORESERVE: usize = 0x4000;
pub const MAP_FIXED_NOREPLACE: usize = 0x100000;

pub const SIGSYS: usize = 31;

/// The process state at its fixed address (SP1 section 4), for reading.
#[inline(always)]
pub fn st() -> &'static ProcState {
    // SAFETY: the loader maps and fills this area before any other shim code runs.
    unsafe { &*((ZONE_BASE + STATE_OFFSET) as *const ProcState) }
}

/// The process state for writing. Callers write single fields through the
/// pointer; concurrent writers from other threads are tolerated by design.
#[inline(always)]
pub fn st_mut() -> *mut ProcState {
    (ZONE_BASE + STATE_OFFSET) as *mut ProcState
}

/// A raw syscall's result is an error: -4095..-1. Not `r < 0`: on arm32 an
/// address above 2 GiB, which a 64-bit kernel gives 32-bit processes for
/// `mmap`, is negative as `isize`.
#[inline(always)]
pub fn is_err(r: isize) -> bool {
    (-4095..0).contains(&r)
}

/// Sets this process's soft stack limit (`prlimit64`, keeping the hard
/// one); returns the old soft limit, or `None` if the call failed.
pub fn set_stack_soft(soft: u64) -> Option<u64> {
    let mut old = [0u64; 2];
    // SAFETY: reading into our own buffer.
    let r = unsafe { sys!(nr::PRLIMIT64, 0, nb_abi::RLIMIT_STACK, 0, old.as_mut_ptr()) };
    if r < 0 {
        return None;
    }
    let new = [soft.min(old[1]), old[1]];
    // SAFETY: valid limit structure.
    let r = unsafe { sys!(nr::PRLIMIT64, 0, nb_abi::RLIMIT_STACK, new.as_ptr(), 0) };
    (r >= 0).then_some(old[0])
}

/// `mmap` that hides the arm32 `mmap2` page-offset convention.
///
/// # Safety
/// Standard `mmap` contract.
pub unsafe fn mmap(addr: usize, len: usize, prot: usize, flags: usize, fd: i32, off: u64) -> isize {
    // SAFETY: forwarded contract.
    unsafe {
        #[cfg(target_arch = "aarch64")]
        {
            sys!(nr::MMAP, addr, len, prot, flags, fd, off)
        }
        #[cfg(target_arch = "arm")]
        {
            sys!(nr::MMAP2, addr, len, prot, flags, fd, off >> 12)
        }
    }
}

/// `ftruncate`. On arm32 as `ftruncate64`, the call 32-bit bionic makes:
/// the phone's seccomp filter for apps does not allow the old one.
///
/// # Safety
/// Plain syscall; `fd` is any descriptor.
pub unsafe fn ftruncate(fd: i32, len: u64) -> isize {
    // SAFETY: forwarded contract.
    unsafe {
        #[cfg(target_arch = "aarch64")]
        {
            sys!(nr::FTRUNCATE, fd, len)
        }
        #[cfg(target_arch = "arm")]
        {
            // EABI: the 64-bit length in an even register pair (r2, r3).
            sys!(nr::FTRUNCATE64, fd, 0, len as u32, (len >> 32) as u32)
        }
    }
}

/// Writes bytes to stderr, ignoring errors.
pub fn eprint(msg: &[u8]) {
    // SAFETY: msg is a valid buffer.
    unsafe { sys!(nr::WRITE, 2, msg.as_ptr(), msg.len()) };
}

/// Formats `v` in decimal into `buf`, returning the used tail.
pub fn fmt_dec(mut v: u64, buf: &mut [u8; 20]) -> &[u8] {
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    &buf[i..]
}

/// Prints `nb: <msg> <n>` to stderr.
pub fn eprint_num(msg: &[u8], n: i64) {
    let mut b = [0u8; 20];
    eprint(b"nb: ");
    eprint(msg);
    if n < 0 {
        eprint(b"-");
    }
    eprint(fmt_dec(n.unsigned_abs(), &mut b));
    eprint(b"\n");
}

/// Prints a message and terminates the whole process.
pub fn die(msg: &[u8], code: i32) -> ! {
    eprint(b"nb-loader: ");
    eprint(msg);
    eprint(b"\n");
    loop {
        // SAFETY: exit_group has no preconditions.
        unsafe { sys!(nr::EXIT_GROUP, code) };
    }
}

/// Length of the NUL-terminated string at `p`, or `None` if no terminator is
/// found within `max` bytes.
///
/// # Safety
/// `p` must be readable up to the terminator or `max` bytes.
pub unsafe fn strnlen(p: *const u8, max: usize) -> Option<usize> {
    let mut n = 0;
    while n < max {
        // SAFETY: within the range the caller vouched for.
        if unsafe { *p.add(n) } == 0 {
            return Some(n);
        }
        n += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// Guest pointers (card H4). The kernel answers a bad pointer with EFAULT; the
// shim, reading the same pointer itself, would crash the guest instead. So
// before reading guest memory it asks the kernel whether a byte of each page
// can be read: `process_vm_readv` on its own process copies like the kernel's
// own user copies do and fails with EFAULT, without a signal. Nothing below
// the lowest address a process can map (Android's mmap_min_addr is 32 KiB)
// is ever readable, which settles NULL plus an offset without a syscall.
// ---------------------------------------------------------------------------

/// Below this, no page can be mapped.
const MIN_MAPPABLE: usize = 0x8000;
const PAGE: usize = 4096;

/// Whether the byte at `p` can be read.
fn byte_readable(p: usize) -> bool {
    let mut b = 0u8;
    let local = [&mut b as *mut u8 as usize, 1usize];
    let remote = [p, 1usize];
    // SAFETY: reads one byte into a local; the kernel checks `p`.
    unsafe {
        let pid = sys!(nr::GETPID);
        sys!(
            nr::PROCESS_VM_READV,
            pid,
            local.as_ptr(),
            1usize,
            remote.as_ptr(),
            1usize,
            0usize
        ) == 1
    }
}

/// Whether the `len` bytes at `p` can be read (`len` 0: always).
pub fn readable(p: *const u8, len: usize) -> bool {
    let p = p as usize;
    if len == 0 {
        return true;
    }
    let Some(end) = p.checked_add(len) else {
        return false;
    };
    if p < MIN_MAPPABLE {
        return false;
    }
    let mut page = p & !(PAGE - 1);
    let mut at = p;
    while at < end {
        if !byte_readable(at) {
            return false;
        }
        page += PAGE;
        at = page;
    }
    true
}

/// Why a guest string could not be read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StrErr {
    /// A byte before the terminator is not readable.
    Fault,
    /// No terminator within the limit.
    TooLong,
}

/// [`strnlen`] for a guest string: each page is checked before it is read.
///
/// # Safety
/// None beyond `p` being an address: unreadable memory is reported, not read.
pub unsafe fn guest_strnlen(p: *const u8, max: usize) -> Result<usize, StrErr> {
    let mut n = 0;
    while n < max {
        let at = p as usize + n;
        if (n == 0 || at & (PAGE - 1) == 0) && !readable(at as *const u8, 1) {
            return Err(StrErr::Fault);
        }
        // SAFETY: the page holding this byte was just found readable.
        if unsafe { *p.add(n) } == 0 {
            return Ok(n);
        }
        n += 1;
    }
    Err(StrErr::TooLong)
}
