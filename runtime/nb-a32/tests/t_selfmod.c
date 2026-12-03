// Card Y10: code changed without cacheflush, as old JITs do (Unity's Mono
// before 2017). Real CPUs may run stale code then, so this runs only under
// nb-a32 (`nb.py test a32`), which must always run the new code. Lines
// starting with '#' are measurements, not checks.
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#define CHECK(name, cond) printf("%-40s %s\n", name, (cond) ? "ok" : "FAIL")

typedef int (*fn_t)(void);

static double now_us(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1e6 + t.tv_nsec / 1e3;
}

// Thumb: movs r0, #v; bx lr
static void put(uint16_t* code, int v) {
    code[0] = 0x2000 | (v & 0xff);
    code[1] = 0x4770;
}

struct Race {
    fn_t fn;
    int bad, run;
};

static void* race_runner(void* p) {
    struct Race* r = p;
    while (__atomic_load_n(&r->run, __ATOMIC_SEQ_CST))
        if (r->fn() != 6) r->bad = 1;
    return NULL;
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    uint16_t* code = mmap(NULL, 4096, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    fn_t fn = (fn_t)((uintptr_t)code | 1);
    put(code, 11);
    __builtin___clear_cache((char*)code, (char*)code + 4);
    CHECK("first code runs", fn() == 11);

    put(code, 22);  // no cacheflush
    CHECK("rewritten without cacheflush", fn() == 22);

    // Many rewrites, each run once: what a JIT patching its code costs.
    int good = 1;
    double t0 = now_us();
    for (int i = 0; i < 2000; i++) {
        put(code, i & 0xff);
        if (fn() != (i & 0xff)) good = 0;
    }
    double plain = (now_us() - t0) / 2000;
    CHECK("2000 rewrites, each runs", good);
    t0 = now_us();
    for (int i = 0; i < 2000; i++) {
        put(code, i & 0xff);
        __builtin___clear_cache((char*)code, (char*)code + 4);
        if (fn() != (i & 0xff)) good = 0;
    }
    double flushed = (now_us() - t0) / 2000;
    CHECK("2000 rewrites with cacheflush", good);
    printf("# rewrite + call: %.1f us without cacheflush, %.1f us with\n", plain, flushed);

    // Code and data on one page: writing the data must not break the code
    // (it is retranslated), and the code sees the data.
    volatile int* data = (volatile int*)(code + 512);
    put(code, 5);
    fn();
    for (int i = 0; i < 100; i++) data[0] = i;
    CHECK("data writes on a code page", fn() == 5 && data[0] == 99);

    // One thread runs code from the page (each run after a write translates
    // and protects it again) while another writes data to it: a write
    // racing with the protection must not crash nb-a32 (the 4.4 boot).
    put(code, 6);
    __builtin___clear_cache((char*)code, (char*)code + 4);
    struct Race r = {fn, 0, 1};
    pthread_t th;
    pthread_create(&th, NULL, race_runner, &r);
    for (int i = 0; i < 200000; i++) data[1] = i;
    CHECK("writes racing with translation", !r.bad && data[1] == 199999);
    // nb-a32 itself writing a call's result there (it converts the 32-bit
    // timespec) while the page is protected.
    // (No guest stores to the page here: one would unprotect it.)
    struct timespec* ts = (struct timespec*)(data + 4);
    struct timespec before;
    int got = 1;
    for (int i = 0; i < 2000; i++) {
        clock_gettime(CLOCK_MONOTONIC, &before);
        usleep(50);  // the other thread translates and protects the page again
        if (clock_gettime(CLOCK_MONOTONIC, ts) != 0 || ts->tv_sec < before.tv_sec) got = 0;
    }
    __atomic_store_n(&r.run, 0, __ATOMIC_SEQ_CST);
    pthread_join(th, NULL);
    CHECK("call results written to a code page", got && !r.bad);

    // The kernel writing code into the page (read from a pipe).
    int p[2];
    pipe(p);
    uint16_t fresh[2] = {0x2000 | 77, 0x4770};
    write(p[1], fresh, sizeof fresh);
    fn();  // translated (and protected) before the read
    int n = read(p[0], code, sizeof fresh);
    CHECK("read() into a code page", n == (int)sizeof fresh && fn() == 77);

    // Made read-only executable and writable again (W^X style).
    put(code, 33);
    mprotect(code, 4096, PROT_READ | PROT_EXEC);
    CHECK("after mprotect RX", fn() == 33);
    mprotect(code, 4096, PROT_READ | PROT_WRITE);
    put(code, 44);
    mprotect(code, 4096, PROT_READ | PROT_EXEC);
    CHECK("W^X flip without cacheflush", fn() == 44);
    return 0;
}
