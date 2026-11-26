//! Userland-exec loader. The real work is in `nb_shim::boot`; this crate only
//! provides the process entry point and the panic handler.
//! Spec: docs/specs/address-space.md.
#![cfg_attr(target_os = "android", no_std, no_main)]

#[cfg(not(target_os = "android"))]
fn main() {}

#[cfg(target_os = "android")]
mod android {
    use core::arch::global_asm;

    // Pull in memcpy and friends; nothing references the crate by name.
    extern crate nb_mem;

    #[cfg(target_arch = "aarch64")]
    global_asm!(
        ".globl _start",
        ".type _start,%function",
        "_start:",
        "mov x29, #0",
        "mov x30, #0",
        "mov x0, sp",
        "bl nb_loader_main",
        "brk #1",
    );

    #[cfg(target_arch = "arm")]
    global_asm!(
        ".syntax unified",
        ".thumb",
        ".globl _start",
        ".type _start,%function",
        ".thumb_func",
        "_start:",
        "mov r0, sp",
        "bl nb_loader_main",
        "udf #1",
    );

    #[unsafe(no_mangle)]
    extern "C" fn nb_loader_main(initial_sp: *mut usize) -> ! {
        // SAFETY: called once from _start with the kernel's initial stack.
        unsafe { nb_shim::boot::loader_main(initial_sp) }
    }

    #[panic_handler]
    fn panic(_: &core::panic::PanicInfo) -> ! {
        nb_shim::sys::die(b"internal error (panic)", 127)
    }
}
