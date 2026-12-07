// Card C7: the program break. `nb.py guest cprog c7`; prints TAP.
#define _GNU_SOURCE
#include <stdio.h>
#include <string.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <unistd.h>

static int num, bad;

static void check(const char *what, int good) {
    num++;
    if (!good) bad++;
    printf("%s %d - %s\n", good ? "ok" : "not ok", num, what);
    fflush(stdout);
}

static char *brk_(void *p) { return (char *)syscall(SYS_brk, p); }

int main(void) {
    char *b0 = brk_(0);
    check("brk(0) gives a break", b0 != 0);
    check("brk(0) again gives the same", brk_(0) == b0);

    char *b1 = brk_(b0 + (8 << 20) + 5);
    check("the break grows by 8 MiB (not page aligned)", b1 == b0 + (8 << 20) + 5);
    memset(b0, 0xab, 8 << 20);
    check("the new memory is writable", b0[0] == (char)0xab && b0[(8 << 20) - 1] == (char)0xab);

    check("the break shrinks", brk_(b0 + 4096) == b0 + 4096);
    check("memory below the break is kept", b0[4095] == (char)0xab);
    check("the break grows again", brk_(b0 + (1 << 20)) == b0 + (1 << 20));
    int zero = 1;
    for (int i = 8192; i < (1 << 20); i += 4096) zero &= b0[i] == 0;
    check("memory given back reads zeros when it returns", zero);

    check("a break below the start is refused", brk_(b0 - 4096) == b0 + (1 << 20));
    check("a break past the arena is refused", brk_(b0 + ((size_t)1 << 40)) == b0 + (1 << 20));

    pid_t c = fork();
    if (c == 0) {
        // The child has its own break, which it may move.
        int ok = brk_(0) == b0 + (1 << 20) && b0[100] == (char)0xab &&
                 brk_(b0 + (2 << 20)) == b0 + (2 << 20);
        _exit(ok ? 0 : 1);
    }
    int st = -1;
    waitpid(c, &st, 0);
    check("a forked child inherits the break and moves its own", WIFEXITED(st) && WEXITSTATUS(st) == 0);
    check("the parent's break did not move", brk_(0) == b0 + (1 << 20));

    void *s = sbrk(0);
    check("libc's sbrk works", s == b0 + (1 << 20) && sbrk(4096) == s && brk_(0) == (char *)s + 4096);

    printf("1..%d\n# %d ok, %d not ok\n", num, num - bad, bad);
    return bad != 0;
}
