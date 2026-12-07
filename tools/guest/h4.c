// Card H4: guest pointer faults. A bad pointer passed to a syscall the shim
// handles must come back as EFAULT, as from the kernel, and not crash the
// caller. Built static by `nb.py guest cprog h4`; prints TAP.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <unistd.h>

static int n_ok, n_bad, num;

static void check(const char *what, long r, int want_errno) {
    int e = errno;
    num++;
    if (r == -1 && e == want_errno) {
        n_ok++;
        printf("ok %d - %s\n", num, what);
    } else {
        n_bad++;
        printf("not ok %d - %s: r=%ld errno=%d (%s)\n", num, what, r, e, strerror(e));
    }
    fflush(stdout);
}

static void check_ok(const char *what, long r) {
    num++;
    if (r >= 0) {
        n_ok++;
        printf("ok %d - %s\n", num, what);
    } else {
        n_bad++;
        printf("not ok %d - %s: errno=%d (%s)\n", num, what, errno, strerror(errno));
    }
    fflush(stdout);
}

int main(void) {
    long pg = sysconf(_SC_PAGESIZE);
    // Two pages: the first readable, the second not.
    char *m = mmap(NULL, 2 * pg, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (m == MAP_FAILED) {
        printf("Bail out! mmap\n");
        return 1;
    }
    char *none = m + pg;
    mprotect(none, pg, PROT_NONE);
    // A path whose terminator would be on the unreadable page.
    char *edge = none - 5;
    memcpy(edge, "/data", 5);

    check("openat((char *)1)", syscall(SYS_openat, AT_FDCWD, (char *)1, O_RDONLY), EFAULT);
    check("openat(PROT_NONE page)", syscall(SYS_openat, AT_FDCWD, none, O_RDONLY), EFAULT);
    check("openat(path running into PROT_NONE)", syscall(SYS_openat, AT_FDCWD, edge, O_RDONLY), EFAULT);
    check("faccessat((char *)16)", syscall(SYS_faccessat, AT_FDCWD, (char *)16, F_OK), EFAULT);
    check("mkdirat(PROT_NONE page)", syscall(SYS_mkdirat, AT_FDCWD, none, 0700), EFAULT);
    check("unlinkat(PROT_NONE page)", syscall(SYS_unlinkat, AT_FDCWD, none, 0), EFAULT);
    check("readlinkat(PROT_NONE page)", syscall(SYS_readlinkat, AT_FDCWD, none, m, 64), EFAULT);
    check("chdir(PROT_NONE page)", syscall(SYS_chdir, none), EFAULT);
    check("getxattr(name on PROT_NONE page)", syscall(SYS_getxattr, "/data", none, m, 64), EFAULT);
    check("execve(PROT_NONE page)", syscall(SYS_execve, none, NULL, NULL), EFAULT);
    check("execve(argv on PROT_NONE page)", syscall(SYS_execve, "/system/bin/sh", none, NULL), EFAULT);

    int s = socket(AF_UNIX, SOCK_STREAM, 0);
    check("connect(address on PROT_NONE page)", syscall(SYS_connect, s, none, sizeof(struct sockaddr_un)), EFAULT);
    check("bind(address at 8)", syscall(SYS_bind, s, (void *)8, sizeof(struct sockaddr_un)), EFAULT);
    close(s);

    // Good pointers still work, including one ending just before the page.
    memcpy(none - 6, "/data", 6);
    check_ok("openat(path ending at the page boundary)", syscall(SYS_openat, AT_FDCWD, none - 6, O_RDONLY));
    check_ok("faccessat(/system/bin/sh)", syscall(SYS_faccessat, AT_FDCWD, "/system/bin/sh", X_OK));

    printf("1..%d\n# %d ok, %d not ok\n", num, n_ok, n_bad);
    return n_bad != 0;
}
