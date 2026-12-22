// Load and store exclusive: success and failure, faults, all sizes, threads
// and processes sharing memory. And faults of VFP loads and stores.
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <ucontext.h>
#include <unistd.h>

#define CHECK(name, cond) printf("%-40s %s\n", name, (cond) ? "ok" : "FAIL")
#define NI __attribute__((noinline))

static sigjmp_buf jb;
static volatile uintptr_t fault_addr;
static volatile uint32_t fault_r0, fault_r2;
static volatile int fault_sig;
static void on_fault(int sig, siginfo_t* si, void* uc) {
    fault_sig = sig;
    fault_addr = (uintptr_t)si->si_addr;
    fault_r0 = ((ucontext_t*)uc)->uc_mcontext.arm_r0;
    fault_r2 = ((ucontext_t*)uc)->uc_mcontext.arm_r2;
    siglongjmp(jb, 1);
}

NI static uint32_t strex_only(uint32_t* p, uint32_t v) {
    uint32_t s;
    __asm__ volatile("clrex\n strex %0, %2, [%1]" : "=&r"(s) : "r"(p), "r"(v) : "memory");
    return s;
}
NI static uint32_t twice(uint32_t* p, uint32_t v) {
    uint32_t s, t, x;
    __asm__ volatile("1: ldrex %2, [%3]\n strex %0, %4, [%3]\n cmp %0, #0\n bne 1b\n strex %1, %4, [%3]"
                     : "=&r"(s), "=&r"(t), "=&r"(x) : "r"(p), "r"(v) : "cc", "memory");
    return s * 16 + t;
}
// the load's destination is its address register
NI static uint32_t same_reg(uint32_t* p) {
    register uint32_t r0 __asm__("r0") = (uint32_t)p;
    __asm__ volatile("ldrex r0, [r0]\n clrex" : "+r"(r0) :: "memory");
    return r0;
}

NI static void add8(uint8_t* p) {
    uint32_t s, x;
    __asm__ volatile("1: ldrexb %1, [%2]\n add %1, #1\n strexb %0, %1, [%2]\n cmp %0, #0\n bne 1b" : "=&r"(s), "=&r"(x) : "r"(p) : "cc", "memory");
}
NI static void add16(uint16_t* p) {
    uint32_t s, x;
    __asm__ volatile("1: ldrexh %1, [%2]\n add %1, #1\n strexh %0, %1, [%2]\n cmp %0, #0\n bne 1b" : "=&r"(s), "=&r"(x) : "r"(p) : "cc", "memory");
}
NI static void add32(uint32_t* p) {
    uint32_t s, x;
    __asm__ volatile("1: ldrex %1, [%2]\n add %1, #1\n strex %0, %1, [%2]\n cmp %0, #0\n bne 1b" : "=&r"(s), "=&r"(x) : "r"(p) : "cc", "memory");
}
NI static void add64(uint64_t* p) {
    uint32_t s;
    uint64_t x;
    __asm__ volatile("1: ldrexd %Q1, %R1, [%2]\n adds %Q1, #1\n adc %R1, #0\n strexd %0, %Q1, %R1, [%2]\n cmp %0, #0\n bne 1b"
                     : "=&r"(s), "=&r"(x) : "r"(p) : "cc", "memory");
}

struct Shared {
    uint8_t b[4];
    uint16_t h[2];
    uint32_t w;
    uint32_t lock, guarded;
    uint64_t d;
};
#define ROUNDS 60000
static void work(struct Shared* s) {
    for (int i = 0; i < ROUNDS; i++) {
        add8(&s->b[i & 3]);
        add16(&s->h[i & 1]);
        add32(&s->w);
        add64(&s->d);
        while (__atomic_exchange_n(&s->lock, 1, __ATOMIC_ACQUIRE)) usleep(0);
        s->guarded++;
        __atomic_store_n(&s->lock, 0, __ATOMIC_RELEASE);
    }
}
static void* worker(void* p) {
    work(p);
    return NULL;
}
static int right(struct Shared* s, unsigned n) {
    n *= ROUNDS;
    return s->w == n && s->d == 0xFFFFFFF0ull + n && s->guarded == n && s->b[0] == (uint8_t)(n / 4) && s->b[3] == (uint8_t)(n / 4) &&
           s->h[0] == (uint16_t)(n / 2) && s->h[1] == (uint16_t)(n / 2);
}

NI static void ldrex_fault(void* p) {
    register void* r0 __asm__("r0") = p;
    __asm__ volatile("ldrex r0, [r0]" : "+r"(r0) :: "memory");
}
NI static void ldrex_strex(void* p) {
    register void* r0 __asm__("r0") = p;
    register uint32_t r2 __asm__("r2") = 77;
    __asm__ volatile("1: ldrex r1, [r0]\n strex r2, r1, [r0]\n cmp r2, #0\n bne 1b" : "+r"(r0), "+r"(r2) :: "r1", "cc", "memory");
}
NI static void ldr_same(void* p) {
    register void* r0 __asm__("r0") = p;
    __asm__ volatile("ldr r0, [r0, #8]" : "+r"(r0) :: "memory");
}
NI static void vldr_s(void* p) { __asm__ volatile("vldr s3, [%0, #4]" ::"r"(p) : "s3"); }
NI static void vldr_d(void* p) { __asm__ volatile("vldr d3, [%0, #8]" ::"r"(p) : "d3"); }
NI static void vstr_s(void* p) { __asm__ volatile("vmov.f32 s3, #1.0\n vstr s3, [%0, #4]" ::"r"(p) : "s3", "memory"); }
NI static void vstr_d(void* p) { __asm__ volatile("vmov.f64 d3, #1.0\n vstr d3, [%0, #8]" ::"r"(p) : "d3", "memory"); }

static void expect(const char* name, void (*f)(void*), void* p, int sig, uint32_t off) {
    fault_sig = 0;
    if (!sigsetjmp(jb, 1)) f(p);
    printf("%-40s sig %d at +%d\n", name, fault_sig, fault_sig ? (int)(fault_addr - (uintptr_t)p) : -1);
    CHECK(name, fault_sig == sig && fault_addr == (uintptr_t)p + off);
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    struct sigaction sa = {.sa_sigaction = on_fault, .sa_flags = SA_SIGINFO};
    sigaction(SIGSEGV, &sa, NULL);
    sigaction(SIGBUS, &sa, NULL);

    uint32_t v = 5;
    CHECK("strex without ldrex fails", strex_only(&v, 9) == 1 && v == 5);
    CHECK("second strex fails", twice(&v, 9) == 1 && v == 9);
    CHECK("ldrex into its address register", same_reg(&v) == 9);

    char* none = mmap(NULL, 8192, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    char* ro = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    for (int i = 0; i < 2; i++) {
        expect("ldrex of no memory", ldrex_fault, none + 16, SIGSEGV, 0);
        CHECK("  keeps r0", fault_r0 == (uint32_t)(none + 16));
        expect("ldr of no memory", ldr_same, none + 16, SIGSEGV, 8);
        CHECK("  keeps r0", fault_r0 == (uint32_t)(none + 16));
        expect("strex to read-only memory", ldrex_strex, ro + 32, SIGSEGV, 0);
        CHECK("  keeps r2", fault_r2 == 77);
        expect("vldr s", vldr_s, none, SIGSEGV, 4);
        expect("vldr d", vldr_d, none, SIGSEGV, 8);
        expect("vstr s", vstr_s, ro, SIGSEGV, 4);
        expect("vstr d", vstr_d, ro, SIGSEGV, 8);
    }
    // the same code on good memory, after its faults
    uint32_t good[8] = {1, 2, 3, 4, 5, 6, 7, 8};
    ldrex_strex(good), vstr_s(good), vstr_d(good), vldr_s(good), vldr_d(good);
    CHECK("the same code works on good memory", good[0] == 1 && good[1] == 0x3F800000 && good[2] == 0 && good[3] == 0x3FF00000);
    expect("ldrex unaligned", ldrex_strex, (char*)good + 2, SIGBUS, 0);

    static struct Shared s;
    s.d = 0xFFFFFFF0;
    pthread_t t[4];
    for (int i = 0; i < 4; i++) pthread_create(&t[i], NULL, worker, &s);
    for (int i = 0; i < 4; i++) pthread_join(t[i], NULL);
    CHECK("four threads, all sizes", right(&s, 4));

    struct Shared* m = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    m->d = 0xFFFFFFF0;
    for (int i = 0; i < 3; i++)
        if (!fork()) work(m), _exit(0);
    while (wait(NULL) > 0) {}
    CHECK("three processes, all sizes", right(m, 3));
    return 0;
}
