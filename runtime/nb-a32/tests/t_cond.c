// Conditional instructions (IT blocks, ARM condition fields): random code,
// made here from a fixed seed, run natively and under nb-a32
// (`nb.py test a32`), which must leave the same registers, flags and memory.
// With an argument "case N", prints that case's code and results.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>

#define CASES 6000
#define DATA 12  // words of r0-r10 and flags before the memory words

static uint32_t seed = 12345;
static uint32_t rnd(void) {
    seed ^= seed << 13, seed ^= seed >> 17, seed ^= seed << 5;
    return seed;
}
static uint32_t below(uint32_t n) { return rnd() % n; }
static uint32_t reg(void) { return below(11); }

// r0 = registers and flags in, out; r1 = code (leaves r11, r12, lr alone)
__attribute__((naked)) static void run_case(uint32_t* s, void* code) {
    __asm__(
        "push {r4-r12, lr}\n"
        "mov r12, r0\n mov r11, r1\n"
        "ldr r0, [r12, #44]\n msr apsr_nzcvqg, r0\n"
        "ldm r12, {r0-r10}\n"
        "blx r11\n"
        "stm r12, {r0-r10}\n"
        "mrs r0, apsr\n str r0, [r12, #44]\n"
        "pop {r4-r12, pc}\n");
}

static uint16_t* put32(uint16_t* p, uint32_t i) {
    *p++ = i >> 16;
    *p++ = i;
    return p;
}

static uint16_t* thumb(uint16_t* p) {
    uint32_t op, d = reg(), n = reg(), m = reg(), s = below(4) == 0;
    uint32_t sh = (below(8) << 12) | (below(4) << 6) | (below(4) << 4);
    static const uint8_t ops[] = {0, 1, 2, 3, 4, 8, 10, 11, 13, 14};
    switch (below(16)) {
    case 0: case 1:
        *p++ = 0x40 + below(0x2000 - 0x40);  // shifts (not by 0, unpredictable in IT), add, subtract
        return p;
    case 2: case 3:
        *p++ = 0x2000 + below(0x2000);  // immediates, CMP too
        return p;
    case 4: case 5:
        *p++ = 0x4000 + below(0x400);  // data processing, TST CMP CMN too
        return p;
    case 6:
        *p++ = 0x4400 | (below(2) << 9) | (m << 3) | (d & 7) | ((d & 8) << 4);  // ADD, MOV high
        return p;
    case 7:
        *p++ = 0xB200 + below(0x100);  // extends
        return p;
    case 8: case 9:
        op = ops[below(sizeof ops)];
        if ((op == 2 || op == 3) && below(2)) n = 15;  // MOV, MVN
        return put32(p, 0xF0000000 | (below(2) << 26) | (op << 21) | (s << 20) | (n << 16) | (below(3) << 12) | (d << 8) | (1 + below(255)));
    case 10: case 11:
        op = ops[below(sizeof ops)];
        if ((op == 2 || op == 3) && below(2)) n = 15;
        return put32(p, 0xEA000000 | (op << 21) | (s << 20) | (n << 16) | sh | (d << 8) | m);
    case 12:
        switch (below(4)) {
        case 0: return put32(p, 0xF2000000 | (below(2) << 26) | (n << 16) | (below(8) << 12) | (d << 8) | below(256));  // ADDW
        case 1: return put32(p, 0xF2A00000 | (below(2) << 26) | (n << 16) | (below(8) << 12) | (d << 8) | below(256));  // SUBW
        default: return put32(p, 0xF2400000 | (below(2) << 23) | (below(2) << 26) | (below(16) << 16) | (below(8) << 12) | (d << 8) | below(256));  // MOVW, MOVT
        }
    case 13: {
        uint32_t lsb = below(32), w = below(32 - lsb), l = ((lsb >> 2) << 12) | ((lsb & 3) << 6);
        switch (below(4)) {
        case 0: return put32(p, 0xF3400000 | (n << 16) | (d << 8) | l | w);          // SBFX
        case 1: return put32(p, 0xF3C00000 | (n << 16) | (d << 8) | l | w);          // UBFX
        case 2: return put32(p, 0xF3600000 | (n << 16) | (d << 8) | l | (lsb + w));  // BFI
        default: return put32(p, 0xF3000000 | (n << 16) | (d << 8) | l | w);         // SSAT
        }
    }
    case 14:
        if (below(2)) return put32(p, 0xFAB0F080 | (m << 16) | (d << 8) | m);               // CLZ
        return put32(p, 0xFB000000 | ((below(2) ? 15 : n) << 12) | (n << 16) | (d << 8) | m);  // MUL, MLA
    default:
        return put32(p, 0xF8C0C000 - 0xC000 + (below(2) << 20) + (12 << 16) + (d << 12) + 48 + 4 * below(8));  // STR, LDR
    }
}

static uint16_t* thumb_case(uint16_t* p) {
    for (int b = 1 + below(4); b; b--) {
        if (below(4) == 0) p = thumb(p);
        uint32_t cond = below(14), n = 1 + below(4);
        uint32_t mask = ((rnd() & 15) << (4 - n + 1) | 1 << (4 - n)) & 15;
        *p++ = 0xBF00 | (cond << 4) | mask;
        while (n--) p = thumb(p);
    }
    *p++ = 0x4770;
    return p;
}

static uint32_t arm(void) {
    uint32_t c = below(5) ? below(14) : 14, op = below(16), s = below(4) == 0, n = reg(), d = reg();
    if (below(8) == 0) return (c << 28) | 0x03000000 | (below(2) << 22) | (below(16) << 16) | (d << 12) | below(4096);  // MOVW, MOVT
    if (below(10) == 0) return (c << 28) | 0x05800000 | (below(2) << 20) | (12 << 16) | (d << 12) | (48 + 4 * below(8));  // STR, LDR
    if (below(10) == 0) return (c << 28) | (s << 20) | (d << 16) | (reg() << 8) | 0x90 | n;                               // MUL
    if (op >= 8 && op < 12) s = 1, d = 0;
    if (op == 13 || op == 15) n = 0;
    uint32_t i = (c << 28) | (op << 21) | (s << 20) | (n << 16) | (d << 12);
    switch (below(3)) {
    case 0: return i | (1 << 25) | below(4096);
    case 1: return i | (below(256) << 4 & 0xFE0) | reg();
    default: return i | (reg() << 8) | (below(4) << 5) | 0x10 | reg();
    }
}

int main(int argc, char** argv) {
    int only = argc > 2 && !strcmp(argv[1], "case") ? atoi(argv[2]) : -1;
    size_t size = 2 * CASES * 128;
    uint16_t* code = mmap(NULL, size, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    static uint16_t* at[2 * CASES + 1];
    uint16_t* p = code;
    for (int i = 0; i < 2 * CASES; i++) {
        if ((uintptr_t)p & 2) *p++ = 0xBF00;
        at[i] = p;
        if (i % 2 == 0) {
            p = thumb_case(p);
        } else {
            uint32_t* a = (uint32_t*)p;
            for (int n = 4 + below(12); n; n--) *a++ = arm();
            *a++ = 0xE12FFF1E;  // bx lr
            p = (uint16_t*)a;
        }
    }
    at[2 * CASES] = p;
    __builtin___clear_cache((char*)code, (char*)p);
    uint32_t h = 0;
    for (int i = 0; i < 2 * CASES; i++) {
        for (int round = 0; round < 4; round++) {
            uint32_t s[DATA + 8];
            for (int k = 0; k < DATA + 8; k++) s[k] = below(3) ? rnd() : below(4) ? below(40) : -below(3);
            s[11] = (rnd() & 0xF80F0000);
            run_case(s, (char*)at[i] + (i % 2 == 0));
            s[11] &= 0xF80F0000;
            uint32_t one = 0;
            for (int k = 0; k < DATA + 8; k++) one = (one ^ s[k]) * 0x01000193 + (one >> 15);
            h = (h ^ one) * 0x01000193 + (h >> 13);
            if (i == only) {
                if (!round) {
                    for (uint16_t* q = at[i]; q < at[i + 1]; q++) printf("%04x ", *q);
                    printf("\n");
                }
                for (int k = 0; k < DATA + 8; k++) printf("%08x ", s[k]);
                printf("\n");
            }
            if (only < 0 && argc > 1 && !strcmp(argv[1], "all")) printf("%d.%d %08x\n", i, round, one);
        }
        if (i % 500 == 499) printf("cases to %d: %08x\n", i, h);
    }
    return 0;
}
