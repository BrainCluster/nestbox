// Card C9: an O_TMPFILE given a name with linkat through /proc/self/fd, as
// Android 9's tombstoned does. `nb.py guest cprog tmpfile`; prints TAP.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static int num, bad;

static void check(const char *what, int good) {
    num++;
    if (!good) bad++;
    printf("%s %d - %s\n", good ? "ok" : "not ok", num, what);
    fflush(stdout);
}

int main(void) {
    const char *dir = "/data/local/tmp";
    const char *name = "/data/local/tmp/nb-tmpfile-test";
    unlink(name);
    int fd = open(dir, O_TMPFILE | O_WRONLY | O_APPEND | O_CLOEXEC, 0640);
    check("O_TMPFILE opens", fd >= 0);
    if (fd < 0) return 1;
    const char text[] = "tombstone contents\n";
    check("it takes writes", write(fd, text, sizeof text - 1) == (ssize_t)(sizeof text - 1));
    char proc[64];
    snprintf(proc, sizeof proc, "/proc/self/fd/%d", fd);
    int r = linkat(AT_FDCWD, proc, AT_FDCWD, name, AT_SYMLINK_FOLLOW);
    check("linkat names it", r == 0);
    if (r != 0) printf("# errno %d (%s)\n", errno, strerror(errno));
    char got[64] = {0};
    int rd = open(name, O_RDONLY | O_CLOEXEC);
    ssize_t n = rd >= 0 ? read(rd, got, sizeof got - 1) : -1;
    check("the name holds what was written", n == (ssize_t)(sizeof text - 1) && strcmp(got, text) == 0);
    struct stat st;
    check("with the mode asked for", stat(name, &st) == 0 && (st.st_mode & 0777) == 0640);
    errno = 0;
    check("linking onto an existing name fails with EEXIST",
          linkat(AT_FDCWD, proc, AT_FDCWD, name, AT_SYMLINK_FOLLOW) == -1 && errno == EEXIST);
    close(fd);
    if (rd >= 0) close(rd);
    unlink(name);
    printf("1..%d\n# %d ok, %d not ok\n", num, num - bad, bad);
    return bad != 0;
}
