// Card P-speed: what apps' native code does most, one kernel each: atomics
// and uncontended mutexes (reference counts, locks), calls through a vtable,
// conditional code on unpredictable data, small copies, text formatting,
// hashing with 64-bit multiplies, and scalar and vector floating point.
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

static uint32_t atomics(void) {
    atomic_int n = 0;
    for (int i = 0; i < 2000000; i++) atomic_fetch_add(&n, i & 3);
    return n;
}
static uint32_t mutexes(void) {
    pthread_mutex_t m = PTHREAD_MUTEX_INITIALIZER;
    volatile uint32_t n = 0;
    for (int i = 0; i < 1000000; i++) {
        pthread_mutex_lock(&m);
        n += i;
        pthread_mutex_unlock(&m);
    }
    return n;
}
struct obj;
typedef uint32_t (*fn)(struct obj*, uint32_t);
struct obj { const fn* vt; uint32_t v; };
static __attribute__((noinline)) uint32_t m0(struct obj* o, uint32_t x) { return o->v += x; }
static __attribute__((noinline)) uint32_t m1(struct obj* o, uint32_t x) { return o->v ^= x; }
static __attribute__((noinline)) uint32_t m2(struct obj* o, uint32_t x) { return o->v -= x * 3; }
static const fn v0[] = {m0}, v1[] = {m1}, v2[] = {m2};
static uint32_t vcalls(void) {
    struct obj o[8];
    const fn* v[] = {v0, v1, v2};
    for (int i = 0; i < 8; i++) o[i] = (struct obj){v[i % 3], i};
    uint32_t s = 0;
    for (int i = 0; i < 8000000; i++) s += o[i & 7].vt[0](&o[i & 7], i);
    return s;
}
static uint32_t branchy(void) {
    uint32_t x = 12345, lo = 0, hi = 0, mx = 0;
    for (int i = 0; i < 10000000; i++) {
        x = x * 1664525 + 1013904223;
        uint32_t k = x >> 8;
        if (k > 0x800000) hi += k; else lo ^= k;
        if (k > mx) mx = k;
    }
    return lo ^ hi ^ mx;
}
static uint32_t copies(void) {
    static uint8_t a[4096], b[4096];
    for (int i = 0; i < 4096; i++) a[i] = i * 7;
    for (int i = 0; i < 1500000; i++) memcpy(b + (i & 63), a + (i & 31), 16 + (i & 127));
    uint32_t s = 0;
    for (int i = 0; i < 4096; i++) s = s * 31 + b[i];
    return s;
}
static uint32_t format(void) {
    char buf[96];
    uint32_t s = 0;
    for (int i = 0; i < 100000; i++) s += snprintf(buf, sizeof buf, "%d:%s=%08x %.2f", i, "key", i * 77, i * 0.5) + buf[3];
    return s;
}
static uint32_t hash64(void) {
    uint64_t h = 0xcbf29ce484222325ull;
    for (int i = 0; i < 10000000; i++) h = (h ^ (uint32_t)i) * 0x100000001b3ull, h ^= h >> 29;
    return (uint32_t)(h ^ (h >> 32));
}
static uint32_t scalarfp(void) {
    float x = 0.1f, y = 0.2f, z = 0.3f;
    for (int i = 0; i < 5000000; i++) {
        float d = x * x + y * y + z * z + 0.5f;
        x = x + (y - x) * 0.01f / d;
        y = y + (z * x - y) * 0.02f;
        z = z + (x * y - z) * 0.03f + 0.001f;
    }
    return (uint32_t)((x + y + z) * 1e6f);
}
static uint32_t vectorfp(void) {
    static float a[1024], b[1024], c[1024];
    for (int i = 0; i < 1024; i++) a[i] = i * 0.5f, b[i] = 1024 - i, c[i] = 0;
    for (int k = 0; k < 10000; k++)
#pragma clang loop vectorize(enable)
        for (int i = 0; i < 1024; i++) c[i] = a[i] * 0.25f + b[i] * c[i] * 0.0005f;
    uint32_t s = 0, w;
    for (int i = 0; i < 1024; i++) memcpy(&w, &c[i], 4), s = s * 31 + w;
    return s;
}

int main(void) {
    static const struct { const char* n; uint32_t (*f)(void); } t[] = {
        {"atomic", atomics}, {"mutex", mutexes}, {"vcall", vcalls}, {"branchy", branchy}, {"copy", copies},
        {"format", format}, {"hash64", hash64}, {"scalarfp", scalarfp}, {"vectorfp", vectorfp}};
    uint32_t sum = 0;
    for (unsigned i = 0; i < sizeof t / sizeof *t; i++) {
        double a = ms();
        uint32_t r = t[i].f();
        printf("%-9s %7.1f ms\n", t[i].n, ms() - a);
        sum = sum * 31 + r;
    }
    printf("sum %08x\n", sum);
    return 0;
}
