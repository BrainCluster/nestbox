/*
 * Nestbox fast path (card R4, docs/specs/rom-build.md section 6): the arm32
 * twin of __nb_svc_arm64.S.
 *
 * The syscall wrappers listed in fastpath.py call __nb_svc instead of
 * "swi #0", with the syscall number in r7 and the arguments in r0-r5.
 * Under Nestbox it hands them to the shim's entry table (the function at
 * offset 16 of the table at 0xBF40_0000); anywhere else it makes the
 * syscall. The result is the raw one (-errno on failure). Every register
 * but r0 is preserved, as by "swi #0": the wrappers keep the caller's r7
 * in ip.
 */
#include <private/bionic_asm.h>

#define NB_TABLE 0xBF400000
#define NB_MAGIC 0x4E424554    /* "NBET" */

    /* ARM state: the pc-relative arithmetic below assumes it. Thumb
     * wrappers reach it through bl (interworking) and pop {..., pc}
     * returns to them. */
    .arm

    .bss
    .align 2
    .hidden __nb_entry
    .type __nb_entry, %object
/* 0: not looked for yet; 1: no entry table (make the syscall); else the
 * shim's entry function. */
__nb_entry:
    .word 0
    .size __nb_entry, 4

ENTRY_PRIVATE(__nb_svc)
    push    {r4, r5, r6, r8, ip, lr}
    .cfi_adjust_cfa_offset 24
    .cfi_rel_offset r4, 0
    .cfi_rel_offset r5, 4
    .cfi_rel_offset r6, 8
    .cfi_rel_offset r8, 12
    .cfi_rel_offset ip, 16
    .cfi_rel_offset lr, 20
.Lagain:
    ldr     r6, .Lentry_off
.Lpc1:
    add     r6, pc, r6
    ldr     r6, [r6]
    cmp     r6, #1
    beq     .Lplain
    cmp     r6, #0
    beq     .Lprobe

    /* entry(nr, &args[6]) on an 8-byte aligned stack. */
    mov     r8, sp
    bic     sp, sp, #7
    sub     sp, sp, #24
    stmia   sp, {r0-r5}
    mov     r0, r7
    mov     r1, sp
    blx     r6
    mov     sp, r8
    pop     {r4, r5, r6, r8, ip, pc}

.Lplain:
    swi     #0
    pop     {r4, r5, r6, r8, ip, pc}

.Lprobe:
    push    {r0-r3, r7}
    sub     sp, sp, #8
    ldr     r0, =NB_TABLE
    mov     r1, #4096
    mov     r2, sp
    ldr     r7, =__NR_mincore
    swi     #0
    add     sp, sp, #8
    mov     r6, #1
    cmp     r0, #0
    bne     1f
    ldr     r0, =NB_TABLE
    ldr     r1, [r0]
    ldr     r2, =NB_MAGIC
    cmp     r1, r2
    bne     1f
    ldr     r1, [r0, #4]
    cmp     r1, #0
    beq     1f
    ldr     r6, [r0, #16]
1:
    ldr     r1, .Lentry_off2
.Lpc2:
    add     r1, pc, r1
    str     r6, [r1]
    pop     {r0-r3, r7}
    b       .Lagain

.Lentry_off:
    .word   __nb_entry - (.Lpc1 + 8)
.Lentry_off2:
    .word   __nb_entry - (.Lpc2 + 8)
    .ltorg
END(__nb_svc)
