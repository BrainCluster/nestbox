// Process groups as Android's libprocessgroup uses them, and who may be
// signalled (the shim's cgroup.rs). `nb.py guest cprog cgroup`.
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

static int n, bad;
static void ok(int cond, const char* what) {
    printf("%sok %d - %s\n", cond ? "" : "not ", ++n, what);
    fflush(stdout);
    if (!cond) bad = 1;
}

static char dir[64], file[80];

// The list as text; the number of lines, or -1.
static int list(char* out, int size) {
    int fd = open(file, O_RDONLY | O_CLOEXEC), lines = 0;
    if (fd < 0) return -1;
    int len = read(fd, out, size - 1);
    close(fd);
    out[len < 0 ? 0 : len] = 0;
    for (char* p = out; *p; p++) lines += *p == '\n';
    return lines;
}

static int has(const char* text, int pid) {
    char want[16];
    int len = snprintf(want, sizeof want, "%d\n", pid);
    for (const char* p = text; p && *p; p = strchr(p, '\n'), p = p ? p + 1 : p)
        if (!strncmp(p, want, len)) return 1;
    return 0;
}

// What cgroup.events says: 1 with processes, 0 without, -1 if it is not there.
static int populated(void) {
    char name[96], text[64];
    snprintf(name, sizeof name, "%s/cgroup.events", dir);
    int fd = open(name, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    int len = pread(fd, text, sizeof text - 1, 0);
    close(fd);
    text[len < 0 ? 0 : len] = 0;
    return !strncmp(text, "populated 1\n", 12) ? 1 : !strncmp(text, "populated 0\n", 12) ? 0 : -2;
}

int main(void) {
    char text[4096], byte;
    int up[2], stop[2];
    pipe(up);
    pipe(stop);
    pid_t app = fork();
    if (app == 0) {
        // As Zygote's child: it makes its own group, then starts a program.
        snprintf(dir, sizeof dir, "/uid_0/pid_%d", getpid());
        snprintf(file, sizeof file, "%s/cgroup.procs", dir);
        mkdir("/uid_0", 0750);
        mkdir(dir, 0750);
        int fd = open(file, O_WRONLY | O_CREAT | O_TRUNC, 0666);
        dprintf(fd, "%d", getpid());
        close(fd);
        pid_t kid = fork();
        if (kid == 0) {
            setsid();  // away from every job-control group
            execl("/system/bin/sleep", "sleep", "60", (char*)NULL);
            _exit(1);
        }
        write(up[1], &kid, sizeof kid);
        read(stop[0], &byte, 1);
        _exit(0);
    }
    pid_t kid = 0;
    read(up[0], &kid, sizeof kid);
    usleep(300000);
    snprintf(dir, sizeof dir, "/uid_0/pid_%d", app);
    snprintf(file, sizeof file, "%s/cgroup.procs", dir);
    ok(list(text, sizeof text) == 2 && has(text, app) && has(text, kid), "the list has the process and the program it started");
    ok(rmdir(dir) == -1 && errno == EBUSY, "a group with processes cannot be removed");
    ok(populated() == 1, "and says so");
    ok(kill(app, 0) == 0 && kill(kid, 0) == 0, "both can be signalled");
    write(stop[1], "x", 1);
    usleep(200000);
    ok(list(text, sizeof text) == 1 && has(text, kid), "a process that ended, not yet waited for, is not in it");
    ok(kill(app, 0) == 0, "but it can be signalled, as in Linux");
    waitpid(app, NULL, 0);
    ok(kill(app, 0) == -1 && errno == ESRCH, "one that is gone cannot");
    ok(kill(kid, SIGKILL) == 0, "the program can be killed through the list");
    ok(populated() == 0, "the group says when that is done");
    ok(list(text, sizeof text) == 0, "then the list is empty");
    ok(rmdir(dir) == 0 && access(dir, F_OK) == -1, "and the group can be removed");
    ok(list(text, sizeof text) == -1 && errno == ENOENT, "with its list");
    ok(populated() == -1 && errno == ENOENT, "and its state");

    // Nestbox's own processes run under the guest's real uid. Signal 0 only
    // asks; the program's parent's parent is the app or the supervisor.
    int strangers = 0, refused = 0;
    for (int pid = 2; pid < 32768; pid++) {
        char name[32], exe[256];
        snprintf(name, sizeof name, "/proc/%d/cmdline", pid);
        int fd = open(name, O_RDONLY | O_CLOEXEC);
        if (fd < 0) continue;
        int len = read(fd, exe, sizeof exe - 1);
        close(fd);
        exe[len < 0 ? 0 : len] = 0;
        if (!strstr(exe, "org.nestbox.app") || strncmp(exe, "org.nestbox.app", 15)) continue;
        strangers++;
        refused += kill(pid, 0) == -1 && errno == ESRCH;
    }
    printf("# %d of Nestbox's own processes, %d refused\n", strangers, refused);
    ok(strangers > 0 && strangers == refused, "Nestbox's own processes cannot be signalled");
    ok(kill(-1, 0) == 0, "signalling everybody does nothing");

    // A new child, killed at once, while it is becoming another program.
    int fine = 1;
    for (int i = 0; i < 40; i++) {
        pid_t p = fork();
        if (p == 0) {
            execl("/system/bin/sleep", "sleep", "60", (char*)NULL);
            _exit(1);
        }
        usleep(i * 150);
        int st;
        if (kill(p, SIGKILL) || waitpid(p, &st, 0) != p || !WIFSIGNALED(st)) fine = 0;
    }
    ok(fine, "a child is killed at any moment of its start");
    printf("1..%d\n", n);
    return bad;
}
