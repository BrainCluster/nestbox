/*
 * Nestbox fast path (card R4, docs/specs/rom-build.md section 6).
 *
 * The syscall wrappers listed in fastpath.py call __nb_svc instead of
 * "svc #0", with the syscall number in x8 and the arguments in x0-x5.
 * Under Nestbox it hands them to the shim's entry table (the function at
 * offset 16 of the table at 0x20_0040_0000, address-space.md section 6), so
 * the call does not trap; anywhere else it makes the syscall. The result
 * is the raw one (-errno on failure), as from "svc #0".
 *
 * The table is looked for once per process, with mincore: this works in
 * the dynamic linker and in static programs before libc is set up, and
 * an unmapped address is an error, not a fault.
 */
#include <private/bionic_asm.h>

#define NB_TABLE_HI 0x20       /* 0x20_0040_0000 */
#define NB_TABLE_MID 0x0040
#define NB_MAGIC_LO 0x4554     /* "NBET" */
#define NB_MAGIC_HI 0x4E42

    .bss
    .align 3
    .hidden __nb_entry
    .type __nb_entry, %object
/* 0: not looked for yet; 1: no entry table (make the syscall); else the
 * shim's entry function. */
__nb_entry:
    .quad 0
    .size __nb_entry, 8

ENTRY_PRIVATE(__nb_svc)
    adrp    x16, __nb_entry
    ldr     x16, [x16, #:lo12:__nb_entry]
    cmp     x16, #1
    b.eq    .Lplain
    cbz     x16, .Lprobe

    /* entry(nr, &args[6]): a C call, so save the frame. */
    stp     x29, x30, [sp, #-64]!
    .cfi_adjust_cfa_offset 64
    .cfi_rel_offset x29, 0
    .cfi_rel_offset x30, 8
    mov     x29, sp
    stp     x0, x1, [sp, #16]
    stp     x2, x3, [sp, #32]
    stp     x4, x5, [sp, #48]
    mov     x0, x8
    add     x1, sp, #16
    blr     x16
    ldp     x29, x30, [sp], #64
    .cfi_adjust_cfa_offset -64
    .cfi_restore x29
    .cfi_restore x30
    ret

.Lplain:
    svc     #0
    ret

.Lprobe:
    stp     x29, x30, [sp, #-96]!
    .cfi_adjust_cfa_offset 96
    .cfi_rel_offset x29, 0
    .cfi_rel_offset x30, 8
    mov     x29, sp
    stp     x0, x1, [sp, #16]
    stp     x2, x3, [sp, #32]
    stp     x4, x5, [sp, #48]
    str     x8, [sp, #64]
    movz    x0, #NB_TABLE_MID, lsl #16
    movk    x0, #NB_TABLE_HI, lsl #32
    mov     x1, #4096
    add     x2, sp, #80
    mov     x8, __NR_mincore
    svc     #0
    mov     x16, #1
    cbnz    x0, 1f
    movz    x9, #NB_TABLE_MID, lsl #16
    movk    x9, #NB_TABLE_HI, lsl #32
    ldr     w10, [x9]
    movz    w11, #NB_MAGIC_LO
    movk    w11, #NB_MAGIC_HI, lsl #16
    cmp     w10, w11
    b.ne    1f
    ldr     w10, [x9, #4]
    cbz     w10, 1f
    ldr     x16, [x9, #16]
1:
    adrp    x9, __nb_entry
    str     x16, [x9, #:lo12:__nb_entry]
    ldp     x0, x1, [sp, #16]
    ldp     x2, x3, [sp, #32]
    ldp     x4, x5, [sp, #48]
    ldr     x8, [sp, #64]
    ldp     x29, x30, [sp], #96
    .cfi_adjust_cfa_offset -96
    .cfi_restore x29
    .cfi_restore x30
    b       __nb_svc
END(__nb_svc)
