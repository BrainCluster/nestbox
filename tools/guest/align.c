// Misaligned ldrd, strd, ldm, stm, vldr, vstr, vldm and vstm of a 32-bit
// program: a 32-bit kernel does them, most 64-bit kernels send SIGBUS, and
// the shim does them there (nb-shim's align.rs). Real faults still reach the
// program. `nb.py guest cprog align --arm32`.
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

static int n, bad;
static void ok(int cond, const char* what) {
    printf("%sok %d - %s\n", cond ? "" : "not ", ++n, what);
    if (!cond) bad = 1;
}

static unsigned char m[256] __attribute__((aligned(8)));
static uint32_t at(int i) {
    uint32_t v;
    memcpy(&v, m + i, 4);
    return v;
}
static void fill(void) {
    for (int i = 0; i < 256; i++) m[i] = i * 7 + 1;
}

#define ARM __attribute__((target("arm"), noinline))
#define THUMB __attribute__((target("thumb"), noinline))
#define BOTH(NAME, ...)                      \
    ARM static int NAME##_arm(void) __VA_ARGS__ \
    THUMB static int NAME##_thumb(void) __VA_ARGS__

BOTH(pair, {
    register uint32_t a asm("r2"), b asm("r3");
    unsigned char* p = m + 1;
    asm volatile("ldrd r2, r3, [%2, #4]" : "=r"(a), "=r"(b) : "r"(p) : "memory");
    uint32_t x = a, y = b;
    int good = x == at(5) && y == at(9);
    a = 0x11223344, b = 0x55667788;
    asm volatile("strd r2, r3, [%0], #8" : "+r"(p) : "r"(a), "r"(b) : "memory");
    return good && p == m + 9 && at(1) == 0x11223344 && at(5) == 0x55667788;
})

BOTH(many, {
    uint32_t a, b, c;
    unsigned char* p = m + 2;
    asm volatile("ldm %0!, {r4, r5, r6}\n mov %1, r4\n mov %2, r5\n mov %3, r6"
                 : "+r"(p), "=&r"(a), "=&r"(b), "=&r"(c) : : "r4", "r5", "r6", "memory");
    int good = p == m + 14 && a == at(2) && b == at(6) && c == at(10);
    asm volatile("mov r4, #4\n mov r5, #5\n stmdb %0!, {r4, r5}" : "+r"(p) : : "r4", "r5", "memory");
    return good && p == m + 6 && at(6) == 4 && at(10) == 5;
})

BOTH(vfp, {
    double d, e;
    float f;
    unsigned char* p = m + 3;
    const double x = 1.5, y = -2.25;
    memcpy(m + 3, &x, 8);
    memcpy(m + 11, &y, 8);
    asm volatile("vldr %P0, [%1]" : "=w"(d) : "r"(p) : "memory");
    int good = d == x;
    asm volatile("vldm %0!, {d16, d17}\n vmov %P1, d16\n vmov %P2, d17"
                 : "+r"(p), "=&w"(d), "=&w"(e) : : "d16", "d17", "memory");
    good = good && p == m + 19 && d == x && e == y;
    asm volatile("vmov.f32 s0, #3.0\n vmov.f64 d16, %P1\n vstr s0, [%0]\n vstmdb %0!, {d16}"
                 : "+r"(p) : "w"(x) : "s0", "d16", "memory");
    memcpy(&f, m + 19, 4);
    memcpy(&d, m + 11, 8);
    return good && p == m + 11 && f == 3.0f && d == x;
})

THUMB static int it_block(void) {
    register uint32_t a asm("r2") = 1, b asm("r3") = 1;
    uint32_t c = 9;
    asm volatile(
        "cmp %3, #0\n"
        "ittee ne\n"
        "ldrdne r2, r3, [%3]\n"
        "movne %2, #7\n"
        "moveq %2, #8\n"
        "moveq r2, #0\n"
        : "+r"(a), "+r"(b), "+r"(c) : "r"(m + 1) : "cc", "memory");
    return c == 7 && a == at(1) && b == at(5);
}

static sigjmp_buf jb;
static volatile int got;
static volatile uintptr_t got_addr;
static void on_bus(int sig, siginfo_t* si, void* uc) {
    (void)uc;
    got = sig;
    got_addr = (uintptr_t)si->si_addr;
    siglongjmp(jb, 1);
}

static int child(int (*f)(void)) {
    int st = 0;
    pid_t p = fork();
    if (p == 0) _exit(f());
    waitpid(p, &st, 0);
    return st;
}
static char past[] = "/data/local/tmp/alignXXXXXX";
// A page of a file that has none.
static volatile int* beyond(void) {
    int fd = mkstemp(past);
    volatile int* p = mmap(NULL, 4096, PROT_READ, MAP_SHARED, fd, 0);
    unlink(past);
    close(fd);
    return p;
}
static volatile int* hole;
static int read_hole(void) { return *hole & 0; }
static int send_bus(void) {
    raise(SIGBUS);
    return 0;
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    printf("1..16\n");
    struct sigaction sa, old;
    sigaction(SIGBUS, NULL, &old);
    ok(old.sa_handler != NULL || old.sa_flags == 0, "the action before is the program's");
    signal(SIGBUS, SIG_DFL);
    fill();
    ok(pair_arm(), "ldrd and strd, ARM");
    fill();
    ok(pair_thumb(), "ldrd and strd, Thumb");
    fill();
    ok(many_arm(), "ldm and stm, ARM");
    fill();
    ok(many_thumb(), "ldm and stm, Thumb");
    fill();
    ok(vfp_arm(), "VFP, ARM");
    fill();
    ok(vfp_thumb(), "VFP, Thumb");
    fill();
    ok(it_block(), "in an IT block");
    hole = beyond();
    int st = child(read_hole);
    ok(WIFSIGNALED(st) && WTERMSIG(st) == SIGBUS, "a real fault kills");
    st = child(send_bus);
    ok(WIFSIGNALED(st) && WTERMSIG(st) == SIGBUS, "so does one that is sent");

    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = on_bus;
    sa.sa_flags = SA_SIGINFO;
    sigaction(SIGBUS, &sa, &old);
    ok(old.sa_handler == SIG_DFL, "the default action is reported");
    sigaction(SIGBUS, NULL, &old);
    ok(old.sa_sigaction == on_bus && (old.sa_flags & SA_SIGINFO), "the handler is reported");
    fill();
    ok(pair_thumb() && !got, "a handler does not see misaligned accesses");
    if (!sigsetjmp(jb, 1)) (void)*hole;
    ok(got == SIGBUS && got_addr == (uintptr_t)hole, "it gets a real fault");
    got = 0;
    sigaction(SIGBUS, &sa, NULL);
    if (!sigsetjmp(jb, 1)) raise(SIGBUS);
    ok(got == SIGBUS, "and one that is sent");
    got = 0;
    sigaction(SIGBUS, &sa, NULL);
    fill();
    ok(many_arm() && !got, "set again, it works again");
    return bad;
}
