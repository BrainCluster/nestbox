// Cards Y3 and Y6: processes (fork, wait, exec of 32-bit and 64-bit
// programs) and the I/O calls with converted structures (msghdr with
// SCM_RIGHTS, poll, select, epoll, eventfd, timerfd).
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <linux/futex.h>
#include <sys/epoll.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <sys/eventfd.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/timerfd.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define CHECK(name, cond) printf("%-40s %s\n", name, (cond) ? "ok" : "FAIL")

int main(int argc, char** argv) {
    if (argc > 1 && !strcmp(argv[1], "child")) {
        // Run by exec below: report what exec gave us.
        printf("child argv: %s %s, env NB_TEST=%s\n", argv[1], argc > 2 ? argv[2] : "-", getenv("NB_TEST"));
        return 7;
    }
    setvbuf(stdout, NULL, _IONBF, 0);

    pid_t pid = fork();
    if (pid == 0) _exit(42);
    int st;
    CHECK("fork + waitpid", waitpid(pid, &st, 0) == pid && WIFEXITED(st) && WEXITSTATUS(st) == 42);
    pid = fork();
    if (pid == 0) {
        raise(SIGTERM);
        _exit(0);
    }
    siginfo_t si;
    memset(&si, 0, sizeof si);
    CHECK("waitid: killed by SIGTERM", waitid(P_PID, pid, &si, WEXITED) == 0 && si.si_pid == pid &&
                                           si.si_code == CLD_KILLED && si.si_status == SIGTERM);
    pid = vfork();
    if (pid == 0) _exit(5);
    CHECK("vfork", waitpid(pid, &st, 0) == pid && WEXITSTATUS(st) == 5);

    // Memory shared between processes: exclusive accesses and a futex.
    volatile int* shm = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    shm[0] = 0;
    shm[1] = 0;
    pid = fork();
    if (pid == 0) {
        for (int i = 0; i < 100000; i++) __atomic_fetch_add(&shm[0], 1, __ATOMIC_SEQ_CST);
        shm[1] = 1;
        syscall(SYS_futex, &shm[1], FUTEX_WAKE, 1, NULL, NULL, 0);
        _exit(0);
    }
    for (int i = 0; i < 100000; i++) __atomic_fetch_add(&shm[0], 1, __ATOMIC_SEQ_CST);
    while (shm[1] == 0) syscall(SYS_futex, &shm[1], FUTEX_WAIT, 0, NULL, NULL, 0);
    waitpid(pid, &st, 0);
    CHECK("shared memory: atomics across processes", shm[0] == 200000);
    CHECK("shared memory: futex wake across processes", shm[1] == 1);

    // exec of this (32-bit) program and of a 64-bit one.
    fflush(stdout);
    pid = fork();
    if (pid == 0) {
        char* av[] = {argv[0], "child", "arg2", NULL};
        char* ev[] = {"NB_TEST=yes", NULL};
        execve(argv[0], av, ev);
        _exit(99);
    }
    CHECK("exec 32-bit: exit code", waitpid(pid, &st, 0) == pid && WEXITSTATUS(st) == 7);
    pid = fork();
    if (pid == 0) {
        execl("/system/bin/sh", "sh", "-c", "exit 3", (char*)NULL);
        _exit(99);
    }
    CHECK("exec 64-bit sh: exit code", waitpid(pid, &st, 0) == pid && WEXITSTATUS(st) == 3);

    // Descriptors over a socket (SCM_RIGHTS), with data in two iovecs.
    int sv[2];
    CHECK("socketpair", socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0);
    int pp[2];
    pipe(pp);
    char cbuf[CMSG_SPACE(2 * sizeof(int))];
    memset(cbuf, 0, sizeof cbuf);
    struct iovec io[2] = {{"he", 2}, {"llo", 3}};
    struct msghdr m = {.msg_iov = io, .msg_iovlen = 2, .msg_control = cbuf, .msg_controllen = sizeof cbuf};
    struct cmsghdr* c = CMSG_FIRSTHDR(&m);
    c->cmsg_level = SOL_SOCKET;
    c->cmsg_type = SCM_RIGHTS;
    c->cmsg_len = CMSG_LEN(2 * sizeof(int));
    memcpy(CMSG_DATA(c), pp, 2 * sizeof(int));
    CHECK("sendmsg with two fds", sendmsg(sv[0], &m, 0) == 5);
    char data[16] = {0};
    char rbuf[CMSG_SPACE(2 * sizeof(int))];
    struct iovec rio = {data, sizeof data};
    struct msghdr r = {.msg_iov = &rio, .msg_iovlen = 1, .msg_control = rbuf, .msg_controllen = sizeof rbuf};
    int got = recvmsg(sv[1], &r, 0);
    struct cmsghdr* rc = CMSG_FIRSTHDR(&r);
    int fds[2] = {-1, -1};
    if (rc && rc->cmsg_type == SCM_RIGHTS) memcpy(fds, CMSG_DATA(rc), sizeof fds);
    CHECK("recvmsg data", got == 5 && !memcmp(data, "hello", 5));
    CHECK("recvmsg fds work", fds[1] >= 0 && write(fds[1], "!", 1) == 1 && read(pp[0], data, 1) == 1 && data[0] == '!');
    CHECK("no MSG_CTRUNC", !(r.msg_flags & MSG_CTRUNC));
    struct ucred cr;
    socklen_t crl = sizeof cr;
    CHECK("SO_PEERCRED", getsockopt(sv[0], SOL_SOCKET, SO_PEERCRED, &cr, &crl) == 0 && cr.pid == getpid());
    struct timeval to = {1, 500000}, to2;
    socklen_t tl = sizeof to2;
    CHECK("SO_RCVTIMEO", setsockopt(sv[0], SOL_SOCKET, SO_RCVTIMEO, &to, sizeof to) == 0 &&
                             getsockopt(sv[0], SOL_SOCKET, SO_RCVTIMEO, &to2, &tl) == 0 && to2.tv_sec == 1 &&
                             to2.tv_usec >= 490000);

    // Readiness. Nothing to read yet: a zero timeout returns at once, and
    // so does a short one (the fds array on the stack, at a high address).
    struct pollfd pf = {sv[1], POLLIN, 0};
    CHECK("poll: timeout 0 returns at once", poll(&pf, 1, 0) == 0);
    CHECK("poll: timeout 20 ms", poll(&pf, 1, 20) == 0);
    write(sv[0], "x", 1);
    CHECK("poll", poll(&pf, 1, 1000) == 1 && (pf.revents & POLLIN));
    fd_set rs;
    FD_ZERO(&rs);
    FD_SET(sv[1], &rs);
    struct timeval tv = {1, 0};
    CHECK("select", select(sv[1] + 1, &rs, NULL, NULL, &tv) == 1 && FD_ISSET(sv[1], &rs));
    int ep = epoll_create1(EPOLL_CLOEXEC);
    struct epoll_event ev = {.events = EPOLLIN, .data.u64 = 0x1122334455667788ULL};
    epoll_ctl(ep, EPOLL_CTL_ADD, sv[1], &ev);
    struct epoll_event out[4];
    CHECK("epoll_wait data.u64", epoll_wait(ep, out, 4, 1000) == 1 && out[0].data.u64 == 0x1122334455667788ULL);
    int efd = eventfd(3, 0);
    uint64_t ev_val = 0;
    CHECK("eventfd", read(efd, &ev_val, 8) == 8 && ev_val == 3);
    int tfd = timerfd_create(CLOCK_MONOTONIC, 0);
    struct itimerspec its = {{0, 0}, {0, 30000000}}, cur;
    CHECK("timerfd_settime", timerfd_settime(tfd, 0, &its, NULL) == 0);
    CHECK("timerfd_gettime", timerfd_gettime(tfd, &cur) == 0 && cur.it_value.tv_sec == 0 && cur.it_value.tv_nsec > 0);
    uint64_t exp = 0;
    CHECK("timerfd fires", read(tfd, &exp, 8) == 8 && exp == 1);
    timer_t tid;
    struct sigevent se = {.sigev_notify = SIGEV_NONE};
    CHECK("timer_create", timer_create(CLOCK_MONOTONIC, &se, &tid) == 0);
    struct itimerspec ti = {{0, 0}, {10, 0}}, tg;
    CHECK("timer_settime/gettime", timer_settime(tid, 0, &ti, NULL) == 0 && timer_gettime(tid, &tg) == 0 &&
                                       tg.it_value.tv_sec >= 9);
    timer_delete(tid);

    // Renaming by overwriting the argument strings, as Android's setArgV0
    // does: /proc/self/cmdline shows the new name (under nb-a32 after its
    // own arguments, which the shim hides in a container).
    size_t block = 0;
    for (int i = 0; i < argc; i++) block += strlen(argv[i]) + 1;
    memset(argv[0], 0, block);
    strcpy(argv[0], "renamed-proc");
    getpid();  // a syscall, at which nb-a32 copies the change
    char cl[4096];
    int cfd = open("/proc/self/cmdline", O_RDONLY);
    int cn = cfd >= 0 ? read(cfd, cl, sizeof cl) : -1;
    int found = 0;
    for (int at = 0; at < cn; at += strlen(cl + at) + 1)
        if (!strcmp(cl + at, "renamed-proc")) found = 1;
    CHECK("cmdline after renaming", found);
    return 0;
}
