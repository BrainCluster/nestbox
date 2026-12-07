//! `brk` (card C7, syscalls.md section 9).
//!
//! The kernel's break belongs to the loader, the program the kernel started,
//! and grows from its end, next to the zone. So the shim keeps the guest's
//! own: an arena reserved without access on the first call (256 MiB on
//! arm64, 64 MiB on arm32), opened with `mprotect` as the break grows and
//! given back to the kernel as it shrinks, so that memory above the break
//! reads zeros again when it comes back. `brk(0)` and any request outside
//! the arena return the current break, as Linux does on failure. The arena
//! is the process's: a fork copies it, an exec starts without one (the shim
//! is loaded anew).

use crate::sys;
use crate::sys::*;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use nb_abi::nr;

#[cfg(target_pointer_width = "64")]
const ARENA: usize = 256 << 20;
#[cfg(target_pointer_width = "32")]
const ARENA: usize = 64 << 20;

const PAGE: usize = 4096;
const MADV_DONTNEED: usize = 4;

static LOCK: AtomicBool = AtomicBool::new(false);
/// Start of the arena; 0 until reserved.
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The current break.
static CUR: AtomicUsize = AtomicUsize::new(0);

fn up(x: usize) -> usize {
    (x + PAGE - 1) & !(PAGE - 1)
}

/// `brk(want)`: the new break, or the old one when the request fails.
pub fn brk(want: usize) -> isize {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    let r = locked(want);
    LOCK.store(false, Ordering::Release);
    r as isize
}

fn locked(want: usize) -> usize {
    let mut base = BASE.load(Ordering::Relaxed);
    if base == 0 {
        // SAFETY: a fresh reservation of our own.
        let m = unsafe {
            mmap(
                0,
                ARENA,
                PROT_NONE,
                MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE,
                -1,
                0,
            )
        };
        if m < 0 {
            // No arena: every growth fails (the answer is never the request).
            return 0;
        }
        base = m as usize;
        BASE.store(base, Ordering::Relaxed);
        CUR.store(base, Ordering::Relaxed);
    }
    let cur = CUR.load(Ordering::Relaxed);
    if want < base || want > base + ARENA {
        return cur;
    }
    let (old_top, new_top) = (up(cur), up(want));
    // SAFETY: both ranges lie inside the arena, which only this code maps.
    unsafe {
        if new_top > old_top
            && sys!(
                nr::MPROTECT,
                old_top,
                new_top - old_top,
                PROT_READ | PROT_WRITE
            ) < 0
        {
            return cur;
        }
        if new_top < old_top {
            sys!(nr::MADVISE, new_top, old_top - new_top, MADV_DONTNEED);
            sys!(nr::MPROTECT, new_top, old_top - new_top, PROT_NONE);
        }
    }
    CUR.store(want, Ordering::Relaxed);
    want
}
