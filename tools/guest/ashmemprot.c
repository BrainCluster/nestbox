/* Ashmem's protection mask (docs/specs/syscalls.md section 14.3): a region
 * made read-only says so, in another process too, takes no new writable
 * mapping, and keeps the writable one it had. Chromium (WebView) aborts
 * when the mask it reads back still allows writing.
 * nb.py guest cprog ashmemprot [--arm32] */
#include <errno.h>
#include <fcntl.h>
#include <linux/ioctl.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

#define SET_SIZE _IOW(0x77, 3, size_t)
#define SET_PROT _IOW(0x77, 5, unsigned long)
#define GET_PROT _IO(0x77, 6)

static int n, bad;
static void ok(int good, const char *what, long got) {
    printf("%s %d - %s (%ld)\n", good ? "ok" : "not ok", ++n, what, got);
    bad += !good;
}

int main(void) {
    int fd = open("/dev/ashmem", O_RDWR | O_CLOEXEC);
    ok(fd >= 0, "open", fd);
    ok(ioctl(fd, SET_SIZE, 8192) == 0, "size", errno);
    int m = ioctl(fd, GET_PROT);
    ok(m & PROT_WRITE, "a new region is writable", m);
    char *rw = mmap(0, 8192, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    ok(rw != MAP_FAILED, "writable mapping", errno);
    ok(ioctl(fd, SET_PROT, PROT_READ) == 0, "made read-only", errno);
    m = ioctl(fd, GET_PROT);
    ok(m == PROT_READ, "it says so", m);
    int pid = fork(), st = 0;
    if (pid == 0) _exit(ioctl(fd, GET_PROT));
    waitpid(pid, &st, 0);
    ok(WEXITSTATUS(st) == PROT_READ, "in another process too", WEXITSTATUS(st));
    ok(ioctl(fd, SET_PROT, PROT_READ | PROT_WRITE) < 0 && errno == EINVAL, "not undone", errno);
    ok(mmap(0, 8192, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0) == MAP_FAILED, "no new writable mapping", errno);
    ok(mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0) == MAP_FAILED, "nor a private one", errno);
    char *ro = mmap(0, 8192, PROT_READ, MAP_SHARED, fd, 0);
    ok(ro != MAP_FAILED, "a mapping for reading", errno);
    strcpy(rw, "x");
    ok(ro != MAP_FAILED && ro[0] == 'x', "the old mapping still writes", 0);
    printf("1..%d\n", n);
    return bad;
}
