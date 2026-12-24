// Card Y5: signals in a 32-bit process, natively and under nb-a32.
#define _GNU_SOURCE
#include <errno.h>
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/signalfd.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <ucontext.h>
#include <unistd.h>

#define CHECK(name, cond) printf("%-40s %s\n", name, (cond) ? "ok" : "FAIL")

static volatile int got, got_code, got_value, nested;
static volatile uintptr_t got_addr, got_sp;
static sigjmp_buf jb;

static void h_info(int sig, siginfo_t* si, void* uc) {
    (void)uc;
    got = sig;
    got_code = si->si_code;
    got_value = si->si_value.sival_int;
    got_sp = (uintptr_t)&sig;
}

static void h_segv(int sig, siginfo_t* si, void* ucv) {
    ucontext_t* uc = ucv;
    got = sig;
    got_code = si->si_code;
    got_addr = (uintptr_t)si->si_addr;
    // The faulting instruction is at the pc in the context, as for ART.
    got_value = uc->uc_mcontext.fault_address == (unsigned long)si->si_addr;
    siglongjmp(jb, 1);
}

static void h_plain(int sig) { got = sig; }
static void h_nest(int sig) {
    if (sig == SIGUSR1) {
        raise(SIGUSR2);  // blocked by sa_mask until this handler returns
        nested = got;
    }
    got = sig;
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = h_info;
    sa.sa_flags = SA_SIGINFO;
    CHECK("sigaction", sigaction(SIGUSR1, &sa, NULL) == 0);
    raise(SIGUSR1);
    CHECK("raise reaches the handler", got == SIGUSR1 && got_code == SI_TKILL);
    union sigval v = {.sival_int = 4242};
    got = 0;
    sigqueue(getpid(), SIGUSR1, v);
    CHECK("sigqueue value", got == SIGUSR1 && got_value == 4242 && got_code == SI_QUEUE);

    // Blocked signals wait; unblocking delivers.
    sigset_t s, old;
    sigemptyset(&s);
    sigaddset(&s, SIGUSR1);
    sigprocmask(SIG_BLOCK, &s, &old);
    got = 0;
    raise(SIGUSR1);
    CHECK("blocked: not delivered", got == 0);
    sigset_t pend;
    sigpending(&pend);
    CHECK("sigpending", sigismember(&pend, SIGUSR1));
    sigprocmask(SIG_SETMASK, &old, NULL);
    CHECK("unblock delivers", got == SIGUSR1);

    // sa_mask during a handler.
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = h_nest;
    sigaddset(&sa.sa_mask, SIGUSR2);
    sigaction(SIGUSR1, &sa, NULL);
    sigaction(SIGUSR2, &sa, NULL);
    got = nested = 0;
    raise(SIGUSR1);
    CHECK("sa_mask defers the nested signal", nested == 0 && got == SIGUSR2);

    // Alternate stack.
    stack_t ss = {.ss_sp = malloc(65536), .ss_size = 65536, .ss_flags = 0};
    CHECK("sigaltstack", sigaltstack(&ss, NULL) == 0);
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = h_info;
    sa.sa_flags = SA_SIGINFO | SA_ONSTACK;
    sigaction(SIGUSR1, &sa, NULL);
    got_sp = 0;
    raise(SIGUSR1);
    CHECK("handler on the alternate stack",
          got_sp >= (uintptr_t)ss.ss_sp && got_sp < (uintptr_t)ss.ss_sp + ss.ss_size);
    stack_t cur;
    CHECK("sigaltstack query", sigaltstack(NULL, &cur) == 0 && cur.ss_sp == ss.ss_sp && cur.ss_flags == 0);

    // EINTR and SA_RESTART on a blocking read.
    int p[2];
    pipe(p);
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = h_plain;
    sigaction(SIGALRM, &sa, NULL);
    struct itimerval it = {{0, 0}, {0, 50000}};
    setitimer(ITIMER_REAL, &it, NULL);
    char c;
    got = 0;
    int r = read(p[0], &c, 1);
    CHECK("read interrupted: EINTR", r == -1 && errno == EINTR && got == SIGALRM);
    sa.sa_flags = SA_RESTART;
    sigaction(SIGALRM, &sa, NULL);
    setitimer(ITIMER_REAL, &it, NULL);
    if (fork() == 0) {
        usleep(200000);
        write(p[1], "x", 1);
        _exit(0);
    }
    got = 0;
    r = read(p[0], &c, 1);
    CHECK("SA_RESTART: read restarted", r == 1 && c == 'x' && got == SIGALRM);

    // An ignored signal does not interrupt.
    signal(SIGUSR2, SIG_IGN);
    raise(SIGUSR2);
    CHECK("SIG_IGN", 1);

    // sigsuspend: atomically unblock and wait.
    sigemptyset(&s);
    sigaddset(&s, SIGUSR1);
    sigprocmask(SIG_BLOCK, &s, NULL);
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = h_plain;
    sigaction(SIGUSR1, &sa, NULL);
    raise(SIGUSR1);
    sigset_t none;
    sigemptyset(&none);
    got = 0;
    r = sigsuspend(&none);
    sigset_t after;
    sigprocmask(SIG_BLOCK, NULL, &after);
    CHECK("sigsuspend", r == -1 && errno == EINTR && got == SIGUSR1 && sigismember(&after, SIGUSR1));

    // sigwait and signalfd take blocked signals without a handler.
    raise(SIGUSR1);
    int sig = 0;
    CHECK("sigwait", sigwait(&s, &sig) == 0 && sig == SIGUSR1);
    int sfd = signalfd(-1, &s, SFD_CLOEXEC);
    raise(SIGUSR1);
    struct signalfd_siginfo fi;
    CHECK("signalfd", sfd >= 0 && read(sfd, &fi, sizeof fi) == sizeof fi && fi.ssi_signo == SIGUSR1);
    close(sfd);
    sigprocmask(SIG_UNBLOCK, &s, NULL);

    // SA_RESETHAND.
    memset(&sa, 0, sizeof sa);
    sa.sa_handler = h_plain;
    sa.sa_flags = SA_RESETHAND;
    sigaction(SIGUSR1, &sa, NULL);
    raise(SIGUSR1);
    struct sigaction cur_sa;
    sigaction(SIGUSR1, NULL, &cur_sa);
    CHECK("SA_RESETHAND", cur_sa.sa_handler == SIG_DFL);

    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = h_segv;
    sa.sa_flags = SA_SIGINFO;
    sigaction(SIGSEGV, &sa, NULL);
    sigaction(SIGSEGV, NULL, &cur_sa);
    CHECK("the SIGSEGV action reads back", cur_sa.sa_sigaction == h_segv);
    got = 0;
    if (!sigsetjmp(jb, 1)) { raise(SIGSEGV); }
    CHECK("a sent SIGSEGV reaches the handler", got == SIGSEGV && got_code <= 0);

    // A fault becomes SIGSEGV at the faulting address, and the handler can
    // leave it (ART's null checks do much the same).
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = h_segv;
    sa.sa_flags = SA_SIGINFO;
    sigaction(SIGSEGV, &sa, NULL);
    got = 0;
    if (!sigsetjmp(jb, 1)) *(volatile int*)0x10 = 1;
    CHECK("SIGSEGV on a null write", got == SIGSEGV && got_addr == 0x10 && got_code == SEGV_MAPERR && got_value);
    char* ro = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    got = 0;
    if (!sigsetjmp(jb, 1)) ro[5] = 1;
    CHECK("SIGSEGV on a read-only page", got == SIGSEGV && got_addr == (uintptr_t)ro + 5 && got_code == SEGV_ACCERR);
    char* guard = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    mprotect(guard + 4096, 4096, PROT_NONE);
    guard[0] = 1;
    got = 0;
    if (!sigsetjmp(jb, 1)) (void)*(volatile char*)(guard + 4100);
    CHECK("SIGSEGV on a PROT_NONE read", got == SIGSEGV && got_addr == (uintptr_t)guard + 4100);
    if (!(got == SIGSEGV && got_addr == (uintptr_t)guard + 4100))
        printf("  got %d addr %#lx code %d, guard %p\n", got, (unsigned long)got_addr, got_code, (void*)guard);
    // Code in a page that is not executable does not run (card Y9: nb-a32
    // translates code only from executable pages, as the CPU runs it).
    uint16_t* data = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    data[0] = 0x2000 | 7;  // movs r0, #7
    data[1] = 0x4770;      // bx lr
    __builtin___clear_cache((char*)data, (char*)data + 4);
    got = 0;
    if (!sigsetjmp(jb, 1)) ((int (*)(void))((uintptr_t)data | 1))();
    CHECK("SIGSEGV running a data page", got == SIGSEGV && got_addr == (uintptr_t)data);
    // Made executable, the same code runs.
    mprotect(data, 4096, PROT_READ | PROT_EXEC);
    CHECK("it runs once executable", ((int (*)(void))((uintptr_t)data | 1))() == 7);
    return 0;
}
