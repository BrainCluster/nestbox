// ARMv8 AArch32 load-acquire and store-release in Thumb (dynarmic patch
// 0009): LDA/STL in byte, halfword and word, their exclusive forms and the
// doubleword pair. Built for ARMv8 (nb.py A32_V8); compared with a native
// run like the other tests.
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define CHECK(name, cond) printf("%-40s %s\n", name, (cond) ? "ok" : "FAIL")

static uint8_t b8[4] = {0x11, 0xa5, 0x22, 0x33};
static uint16_t h16[3] = {0x1111, 0xbeef, 0x2222};
static uint32_t w32[3] = {1, 0xdeadbeef, 2};
static uint64_t d64[2] __attribute__((aligned(8))) = {0x0123456789abcdefULL, 0};
static uint32_t counter;

static uint32_t ldab(void* p) { uint32_t v; __asm__ volatile("ldab %0, [%1]" : "=r"(v) : "r"(p) : "memory"); return v; }
static uint32_t ldah(void* p) { uint32_t v; __asm__ volatile("ldah %0, [%1]" : "=r"(v) : "r"(p) : "memory"); return v; }
static uint32_t lda(void* p) { uint32_t v; __asm__ volatile("lda %0, [%1]" : "=r"(v) : "r"(p) : "memory"); return v; }
static void stlb(void* p, uint32_t v) { __asm__ volatile("stlb %0, [%1]" : : "r"(v), "r"(p) : "memory"); }
static void stlh(void* p, uint32_t v) { __asm__ volatile("stlh %0, [%1]" : : "r"(v), "r"(p) : "memory"); }
static void stl(void* p, uint32_t v) { __asm__ volatile("stl %0, [%1]" : : "r"(v), "r"(p) : "memory"); }

// Returns the store-exclusive status (0: stored).
static uint32_t incb(uint8_t* p, uint32_t* old) {
    uint32_t v, s;
    __asm__ volatile("ldaexb %0, [%2]\n\tadd %0, %0, #1\n\tstlexb %1, %0, [%2]"
                     : "=&r"(v), "=&r"(s) : "r"(p) : "memory");
    *old = v - 1;
    return s;
}
static uint32_t inch(uint16_t* p, uint32_t* old) {
    uint32_t v, s;
    __asm__ volatile("ldaexh %0, [%2]\n\tadd %0, %0, #1\n\tstlexh %1, %0, [%2]"
                     : "=&r"(v), "=&r"(s) : "r"(p) : "memory");
    *old = v - 1;
    return s;
}
static uint32_t incw(uint32_t* p, uint32_t* old) {
    uint32_t v, s;
    __asm__ volatile("ldaex %0, [%2]\n\tadd %0, %0, #1\n\tstlex %1, %0, [%2]"
                     : "=&r"(v), "=&r"(s) : "r"(p) : "memory");
    *old = v - 1;
    return s;
}
static uint32_t swapd(uint64_t* p, uint64_t nv, uint64_t* old) {
    uint32_t lo, hi, s;
    uint32_t nlo = (uint32_t)nv, nhi = (uint32_t)(nv >> 32);
    __asm__ volatile("ldaexd %0, %1, [%3]\n\tstlexd %2, %4, %5, [%3]"
                     : "=&r"(lo), "=&r"(hi), "=&r"(s) : "r"(p), "r"(nlo), "r"(nhi) : "memory");
    *old = ((uint64_t)hi << 32) | lo;
    return s;
}
// A store-exclusive with no reservation fails.
static uint32_t stlex_alone(uint32_t* p, uint32_t v) {
    uint32_t s;
    __asm__ volatile("clrex\n\tstlex %0, %1, [%2]" : "=&r"(s) : "r"(v), "r"(p) : "memory");
    return s;
}

static void* worker(void* arg) {
    (void)arg;
    for (int i = 0; i < 20000; i++) {
        uint32_t old;
        while (incw(&counter, &old) != 0) {
        }
    }
    return NULL;
}

int main(void) {
    CHECK("ldab zero-extends", ldab(&b8[1]) == 0xa5);
    CHECK("ldah zero-extends", ldah(&h16[1]) == 0xbeef);
    CHECK("lda", lda(&w32[1]) == 0xdeadbeef);

    stlb(&b8[1], 0x1ff);
    CHECK("stlb stores one byte", b8[0] == 0x11 && b8[1] == 0xff && b8[2] == 0x22);
    stlh(&h16[1], 0x1cafe);
    CHECK("stlh stores one halfword", h16[0] == 0x1111 && h16[1] == 0xcafe && h16[2] == 0x2222);
    stl(&w32[1], 0x12345678);
    CHECK("stl stores one word", w32[0] == 1 && w32[1] == 0x12345678 && w32[2] == 2);

    uint32_t old = 0, s;
    b8[1] = 0xff;
    s = incb(&b8[1], &old);
    CHECK("ldaexb/stlexb", s == 0 && old == 0xff && b8[1] == 0 && b8[2] == 0x22);
    h16[1] = 0xffff;
    s = inch(&h16[1], &old);
    CHECK("ldaexh/stlexh", s == 0 && old == 0xffff && h16[1] == 0 && h16[2] == 0x2222);
    w32[1] = 41;
    s = incw(&w32[1], &old);
    CHECK("ldaex/stlex", s == 0 && old == 41 && w32[1] == 42 && w32[2] == 2);
    uint64_t o64 = 0;
    s = swapd(&d64[0], 0xfedcba9876543210ULL, &o64);
    CHECK("ldaexd/stlexd", s == 0 && o64 == 0x0123456789abcdefULL && d64[0] == 0xfedcba9876543210ULL && d64[1] == 0);
    w32[1] = 5;
    s = stlex_alone(&w32[1], 6);
    CHECK("stlex without a reservation fails", s == 1 && w32[1] == 5);

    pthread_t t[4];
    for (int i = 0; i < 4; i++) pthread_create(&t[i], NULL, worker, NULL);
    for (int i = 0; i < 4; i++) pthread_join(t[i], NULL);
    CHECK("4 threads count with ldaex/stlex", counter == 4 * 20000);
    return 0;
}
