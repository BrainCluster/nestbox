// Code in data memory: phones of Android 2's time ran it, old games rely on
// it, and the shim allows it to a 32-bit program until its first real fault
// (nb-shim's trap.rs, old_code). `nb.py guest cprog oldcode --arm32`.
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

static int n, bad;
static void ok(int cond, const char* what) {
    printf("%sok %d - %s\n", cond ? "" : "not ", ++n, what);
    if (!cond) bad = 1;
}

static sigjmp_buf jb;
static volatile int got;
static volatile uintptr_t got_addr;
static void on_segv(int sig, siginfo_t* si, void* uc) {
    (void)uc;
    got = sig;
    got_addr = (uintptr_t)si->si_addr;
    siglongjmp(jb, 1);
}

static uint16_t* code(int flags, int value) {
    uint16_t* p = mmap(NULL, 8192, PROT_READ | PROT_WRITE, flags | MAP_ANONYMOUS, -1, 0);
    p[2048] = 0x2000 | value;  // movs r0, #value (Thumb), in the second page
    p[2049] = 0x4770;          // bx lr
    __builtin___clear_cache((char*)(p + 2048), (char*)(p + 2050));
    return p + 2048;
}

static int run(uint16_t* p) {
    got = 0;
    if (sigsetjmp(jb, 1)) return -1;
    return ((int (*)(void))((uintptr_t)p | 1))();
}

static void* run_thread(void* p) { return (void*)(intptr_t)run(p); }

// Code in the mapping that is also the running thread's stack.
static int on_own_stack(void) {
    const size_t size = 256 * 1024;
    uint16_t* p = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    p[0] = 0x2006;  // movs r0, #6
    p[1] = 0x4770;
    __builtin___clear_cache((char*)p, (char*)(p + 2));
    pthread_attr_t a;
    pthread_t t;
    void* ret = (void*)-2;
    pthread_attr_init(&a);
    if (pthread_attr_setstack(&a, p, size) || pthread_create(&t, &a, run_thread, p)) return -3;
    pthread_join(t, &ret);
    return (int)(intptr_t)ret;
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    printf("1..9\n");
    struct sigaction sa, old;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = on_segv;
    sa.sa_flags = SA_SIGINFO;
    sigaction(SIGSEGV, &sa, NULL);
    sigaction(SIGSEGV, NULL, &old);
    ok(old.sa_sigaction == on_segv, "the handler reads back");
    sigaction(SIGSEGV, &sa, &old);
    ok(old.sa_sigaction == on_segv, "and comes back as the old one");
    uint16_t* p = code(MAP_PRIVATE, 9);
    ok(run(p) == 9 && !got, "code in data memory runs");
    p[8] = 1;
    ok(run(code(MAP_PRIVATE, 7)) == 7 && !got, "a second time, elsewhere");
    ok(on_own_stack() == 6, "in the mapping of the thread's own stack");
    pid_t child = fork();
    if (child == 0) _exit(run(code(MAP_PRIVATE, 5)));
    int st = 0;
    waitpid(child, &st, 0);
    ok(WIFEXITED(st) && WEXITSTATUS(st) == 5, "in a forked process");
    got = 0;
    if (!sigsetjmp(jb, 1)) raise(SIGSEGV);
    ok(got == SIGSEGV, "a sent SIGSEGV reaches the handler");
    sigaction(SIGSEGV, &sa, NULL);
    got = 0;
    if (!sigsetjmp(jb, 1)) *(volatile int*)0x10 = 1;
    ok(got == SIGSEGV && got_addr == 0x10, "so does a null write");
    ok(run(code(MAP_PRIVATE, 3)) == -1 && got == SIGSEGV, "after which data memory faults");
    return bad;
}
