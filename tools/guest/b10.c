// Card B10: a non-blocking binder read with no work returns EAGAIN.
// Needs a booted guest (the broker runs with it): `nb.py guest cprog b10`
// after `guest boot --keep`. Prints TAP.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

struct bwr {
    uint64_t write_size, write_consumed, write_buffer;
    uint64_t read_size, read_consumed, read_buffer;
};
#define BINDER_WRITE_READ _IOWR('b', 1, struct bwr)
#define BC_ENTER_LOOPER _IO('c', 12)
#define BR_NOOP _IO('r', 12)

static int num, bad;

static void check(const char *what, int good) {
    num++;
    if (!good) bad++;
    printf("%s %d - %s\n", good ? "ok" : "not ok", num, what);
    fflush(stdout);
}

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

int main(void) {
    int fd = open("/dev/binder", O_RDWR | O_CLOEXEC | O_NONBLOCK);
    check("/dev/binder opens with O_NONBLOCK", fd >= 0);
    if (fd < 0) return 1;
    void *m = mmap(NULL, 128 * 1024, PROT_READ, MAP_PRIVATE | MAP_NORESERVE, fd, 0);
    check("the receive buffer maps", m != MAP_FAILED);

    // A new thread's first read returns at once with BR_NOOP alone, as the
    // driver's does (its "need return" state). That one is not the test.
    uint32_t cmd = BC_ENTER_LOOPER;
    uint32_t rbuf[64];
    struct bwr b0 = {sizeof cmd, 0, (uintptr_t)&cmd, sizeof rbuf, 0, (uintptr_t)rbuf};
    int r = ioctl(fd, BINDER_WRITE_READ, &b0);
    check("a new thread's first read returns BR_NOOP", r == 0 && b0.read_consumed == 4 && rbuf[0] == BR_NOOP);

    // Now there is nothing for the thread: the read must not wait.
    struct bwr b = {sizeof cmd, 0, (uintptr_t)&cmd, sizeof rbuf, 0, (uintptr_t)rbuf};
    double t0 = now();
    r = ioctl(fd, BINDER_WRITE_READ, &b);
    int e = errno;
    double dt = now() - t0;
    printf("# r=%d errno=%d write_consumed=%llu read_consumed=%llu in %.3f s\n", r, e,
           (unsigned long long)b.write_consumed, (unsigned long long)b.read_consumed, dt);
    check("a read with no work fails with EAGAIN", r == -1 && e == EAGAIN);
    check("it does not wait", dt < 0.5);
    check("the write part was done", b.write_consumed == sizeof cmd);
    check("nothing was read", b.read_consumed == 0);

    // Again with nothing to write: still EAGAIN, and the connection is in
    // step (a second answer would show up here as data).
    struct bwr b2 = {0, 0, 0, sizeof rbuf, 0, (uintptr_t)rbuf};
    r = ioctl(fd, BINDER_WRITE_READ, &b2);
    check("a second read fails the same way", r == -1 && errno == EAGAIN && b2.read_consumed == 0);

    struct pollfd p = {fd, POLLIN, 0};
    check("poll reports nothing to read", poll(&p, 1, 0) == 0);

    printf("1..%d\n# %d ok, %d not ok\n", num, num - bad, bad);
    return bad != 0;
}
