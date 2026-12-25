// SWP and SWPB, the atomic swap of ARMv5 code (old game engines build their
// locks on it): results, faults, and threads swapping at the same time.
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <ucontext.h>
#include <unistd.h>

#define CHECK(name, cond) printf("%-40s %s\n", name, (cond) ? "ok" : "FAIL")
#define ARM __attribute__((noinline, target("arm")))

static sigjmp_buf jb;
static volatile uintptr_t fault_addr;
static volatile uint32_t fault_r0;
static void on_fault(int sig, siginfo_t* si, void* uc) {
    (void)sig;
    fault_addr = (uintptr_t)si->si_addr;
    fault_r0 = ((ucontext_t*)uc)->uc_mcontext.arm_r0;
    siglongjmp(jb, 1);
}

#define REGS(v, p)                              \
    register uint32_t r0 __asm__("r0") = 77;    \
    register uint32_t r1 __asm__("r1") = (v);   \
    register void* r2 __asm__("r2") = (p)
ARM static uint32_t swp(uint32_t* p, uint32_t v) {
    REGS(v, p);
    __asm__ volatile(".inst 0xE1020091 @ swp r0, r1, [r2]" : "+r"(r0) : "r"(r1), "r"(r2) : "memory");
    return r0;
}
ARM static uint32_t swpb(uint8_t* p, uint32_t v) {
    REGS(v, p);
    __asm__ volatile(".inst 0xE1420091 @ swpb r0, r1, [r2]" : "+r"(r0) : "r"(r1), "r"(r2) : "memory");
    return r0;
}
ARM static uint32_t swp_same(uint32_t* p, uint32_t v) {
    REGS(v, p);
    (void)r0;
    __asm__ volatile(".inst 0xE1021091 @ swp r1, r1, [r2]" : "+r"(r1) : "r"(r2) : "memory");
    return r1;
}
ARM static uint32_t swp_if(uint32_t* p, uint32_t v, int yes) {
    REGS(v, p);
    __asm__ volatile("cmp %3, #0\n .inst 0x11020091 @ swpne r0, r1, [r2]\n addne r0, r0, #1" : "+r"(r0) : "r"(r1), "r"(r2), "r"(yes) : "cc", "memory");
    return r0;
}

struct Shared {
    uint32_t lock, guarded, slot;
    uint8_t block, bslot;
    uint32_t bguarded;
    uint32_t sum;  // of every value left over after the swaps
};
#define ROUNDS 60000
static void work(struct Shared* s, uint32_t token) {
    uint32_t b = token;
    for (int i = 0; i < ROUNDS; i++) {
        while (swp(&s->lock, 1)) usleep(0);
        s->guarded++;
        swp(&s->lock, 0);
        while (swpb(&s->block, 1)) usleep(0);
        s->bguarded++;
        swpb(&s->block, 0);
    }
    // Tokens change hands: each one must still exist at the end.
    for (int i = 0; i < ROUNDS * 4; i++) token = swp_same(&s->slot, token), b = swpb(&s->bslot, b);
    __atomic_fetch_add(&s->sum, token * 256 + b, __ATOMIC_SEQ_CST);
}
static struct Shared shared;
static void* worker(void* p) {
    work(&shared, (uint32_t)(uintptr_t)p);
    return NULL;
}
static int right(struct Shared* s, unsigned n) {
    unsigned tokens = (1u << n) - 1;
    printf("  %u %u %x\n", s->guarded, s->bguarded, s->sum + s->slot * 256 + s->bslot);
    return s->guarded == n * ROUNDS && s->bguarded == n * ROUNDS && s->sum + s->slot * 256 + s->bslot == tokens * 257;
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    struct sigaction sa = {.sa_sigaction = on_fault, .sa_flags = SA_SIGINFO};
    sigaction(SIGSEGV, &sa, NULL);

    uint32_t v = 0x11223344;
    CHECK("swp", swp(&v, 0xAABBCCDD) == 0x11223344 && v == 0xAABBCCDD);
    CHECK("swpb", swpb((uint8_t*)&v + 1, 0x155) == 0xCC && v == 0xAABB55DD);
    CHECK("swp of one register", swp_same(&v, 9) == 0xAABB55DD && v == 9);
    CHECK("swpne, not done", swp_if(&v, 5, 0) == 77 && v == 9);
    CHECK("swpne, done", swp_if(&v, 5, 1) == 10 && v == 5);

    char* none = mmap(NULL, 4096, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    char* ro = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (!sigsetjmp(jb, 1)) swp((uint32_t*)(none + 16), 1);
    CHECK("swp of no memory", fault_addr == (uintptr_t)none + 16 && fault_r0 == 77);
    if (!sigsetjmp(jb, 1)) swp((uint32_t*)(ro + 32), 1);
    CHECK("swp of read-only memory", fault_addr == (uintptr_t)ro + 32 && fault_r0 == 77);

    pthread_t t[4];
    for (uintptr_t i = 0; i < 4; i++) pthread_create(&t[i], NULL, worker, (void*)(1u << i));
    for (int i = 0; i < 4; i++) pthread_join(t[i], NULL);
    CHECK("four threads", right(&shared, 4));

    struct Shared* m = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    for (int i = 0; i < 3; i++)
        if (!fork()) work(m, 1u << i), _exit(0);
    while (wait(NULL) > 0) {}
    CHECK("three processes", right(m, 3));
    return 0;
}
