// Card Y9: what a syscall costs a 32-bit program, natively and under
// nb-a32. Each line: the call, nanoseconds per call (best of 3 runs).
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

static double now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1e9 + t.tv_nsec;
}

#define N 200000

static void report(const char* name, void (*fn)(void)) {
    double best = 1e18;
    for (int r = 0; r < 3; r++) {
        double t0 = now_ns();
        fn();
        double d = (now_ns() - t0) / N;
        if (d < best) best = d;
    }
    printf("%-28s %8.0f ns\n", name, best);
}

static void b_getppid(void) {
    for (int i = 0; i < N; i++) syscall(SYS_getppid);
}

static void b_clock(void) {
    struct timespec t;
    for (int i = 0; i < N; i++) clock_gettime(CLOCK_MONOTONIC, &t);
}

static int dev_null;
static void b_write(void) {
    char c = 0;
    for (int i = 0; i < N; i++) write(dev_null, &c, 1);
}

static volatile int word;
static void b_futex(void) {
    for (int i = 0; i < N; i++) syscall(SYS_futex, &word, 1 /* FUTEX_WAKE */, 1, 0, 0, 0);
}

static void b_loop(void) {
    // No syscall: a baseline of the loop itself.
    for (volatile int i = 0; i < N; i++) {
    }
}

int main(void) {
    dev_null = open("/dev/null", 1);
    report("empty loop", b_loop);
    report("getppid", b_getppid);
    report("clock_gettime (libc)", b_clock);
    report("write 1 byte to /dev/null", b_write);
    report("futex wake, no waiter", b_futex);
    return 0;
}
