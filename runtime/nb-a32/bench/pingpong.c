// Card Y9: round trips between two threads (futex) and two processes
// (pipes), natively and under nb-a32: how fast a translated thread wakes
// up and answers. Each line: microseconds per round trip.
#include <linux/futex.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define N 20000

static double now_us(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1e6 + t.tv_nsec / 1e3;
}

static atomic_int turn;

static void wait_for(int v) {
    int cur;
    while ((cur = atomic_load(&turn)) != v) syscall(SYS_futex, &turn, FUTEX_WAIT_PRIVATE, cur, NULL, NULL, 0);
}

static void give(int v) {
    atomic_store(&turn, v);
    syscall(SYS_futex, &turn, FUTEX_WAKE_PRIVATE, 1, NULL, NULL, 0);
}

static void* other(void* arg) {
    (void)arg;
    for (int i = 0; i < N; i++) {
        wait_for(1);
        give(0);
    }
    return NULL;
}

int main(void) {
    pthread_t t;
    pthread_create(&t, NULL, other, NULL);
    double t0 = now_us();
    for (int i = 0; i < N; i++) {
        give(1);
        wait_for(0);
    }
    printf("futex ping-pong (threads)    %6.1f us\n", (now_us() - t0) / N);
    pthread_join(t, NULL);

    int a[2], b[2];
    pipe(a);
    pipe(b);
    pid_t pid = fork();
    char c = 0;
    if (pid == 0) {
        for (int i = 0; i < N; i++) {
            read(a[0], &c, 1);
            write(b[1], &c, 1);
        }
        _exit(0);
    }
    t0 = now_us();
    for (int i = 0; i < N; i++) {
        write(a[1], &c, 1);
        read(b[0], &c, 1);
    }
    printf("pipe ping-pong (processes)   %6.1f us\n", (now_us() - t0) / N);
    waitpid(pid, NULL, 0);
    return 0;
}
