// Card Y3: files, directories, time and memory calls whose 32-bit
// structures nb-a32 converts. Prints only what is the same in every run,
// natively and translated; `nb.py test a32` compares the two.
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/statfs.h>
#include <sys/syscall.h>
#include <sys/sysinfo.h>
#include <sys/time.h>
#include <sys/times.h>
#include <sys/uio.h>
#include <sys/utsname.h>
#include <time.h>
#include <unistd.h>

#define CHECK(name, cond) printf("%-40s %s\n", name, (cond) ? "ok" : "FAIL")

int main(int argc, char** argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    const char* dir = argc > 1 ? argv[1] : "/data/local/tmp/a32/tdir";
    char p[512];
    mkdir(dir, 0755);
    snprintf(p, sizeof p, "%s/f", dir);
    unlink(p);

    // open, write, readv/writev, lseek, pread/pwrite with 64-bit offsets.
    int fd = open(p, O_RDWR | O_CREAT | O_TRUNC | O_CLOEXEC, 0640);
    CHECK("open", fd >= 0);
    struct iovec iov[3] = {{"abc", 3}, {"", 0}, {"defgh", 5}};
    CHECK("writev", writev(fd, iov, 3) == 8);
    char buf[64] = {0};
    CHECK("pread", pread(fd, buf, 4, 2) == 4 && memcmp(buf, "cdef", 4) == 0);
    CHECK("pwrite64 past 4 GiB", pwrite64(fd, "Z", 1, 0x100000005LL) == 1);
    CHECK("lseek64 end", lseek64(fd, 0, SEEK_END) == 0x100000006LL);
    printf("lseek32 past 4 GiB: %ld\n", (long)lseek(fd, 0, SEEK_END));
    CHECK("pread64 past 4 GiB", pread64(fd, buf, 1, 0x100000005LL) == 1 && buf[0] == 'Z');
    CHECK("ftruncate64", ftruncate64(fd, 0x200000000LL) == 0);
    lseek(fd, 0, SEEK_SET);
    char a[3], b[5];
    struct iovec rv[2] = {{a, 3}, {b, 5}};
    CHECK("readv", readv(fd, rv, 2) == 8 && memcmp(a, "abc", 3) == 0 && memcmp(b, "defgh", 5) == 0);

    // stat64 fields.
    struct stat st;
    CHECK("fstat size", fstat(fd, &st) == 0 && st.st_size == 0x200000000LL);
    CHECK("fstat mode", (st.st_mode & 07777) == 0640 && S_ISREG(st.st_mode));
    struct stat st2;
    CHECK("stat ino matches fstat", stat(p, &st2) == 0 && st2.st_ino == st.st_ino && st2.st_dev == st.st_dev);
    CHECK("fstatat", fstatat(AT_FDCWD, p, &st2, 0) == 0 && st2.st_nlink == 1);
    CHECK("stat blksize", st.st_blksize > 0);
    CHECK("stat times", st.st_mtime > 1600000000);
    struct timespec ts[2] = {{1000000000, 123456789}, {1100000000, 987654321}};
    CHECK("utimensat", utimensat(AT_FDCWD, p, ts, 0) == 0 && stat(p, &st2) == 0 &&
                           st2.st_atime == 1000000000 && st2.st_mtim.tv_nsec == 987654321);
    struct timeval tv[2] = {{1200000000, 5}, {1300000000, 7}};
    CHECK("utimes", utimes(p, tv) == 0 && stat(p, &st2) == 0 && st2.st_mtime == 1300000000 &&
                        st2.st_mtim.tv_nsec == 7000);

    // fcntl locks: struct flock64.
    struct flock64 l = {.l_type = F_WRLCK, .l_whence = SEEK_SET, .l_start = 0x100000000LL, .l_len = 10};
    CHECK("F_SETLK64", fcntl(fd, F_SETLK64, &l) == 0);
    l.l_type = F_RDLCK;
    CHECK("F_GETLK64", fcntl(fd, F_GETLK64, &l) == 0 && l.l_type == F_UNLCK);
    CHECK("F_GETFD cloexec", fcntl(fd, F_GETFD) == FD_CLOEXEC);
    CHECK("dup2 same fd", dup2(fd, fd) == fd);
    close(fd);

    // Directories: getdents64 through readdir.
    for (int i = 0; i < 40; i++) {
        snprintf(p, sizeof p, "%s/entry-%02d", dir, i);
        close(open(p, O_CREAT | O_WRONLY, 0600));
    }
    DIR* d = opendir(dir);
    int n = 0, seen17 = 0;
    struct dirent* e;
    while (d && (e = readdir(d))) {
        n++;
        if (!strcmp(e->d_name, "entry-17") && e->d_type == DT_REG) seen17 = 1;
    }
    if (d) closedir(d);
    CHECK("readdir count", n == 43);  // . .. f entry-*
    CHECK("readdir type", seen17);
    snprintf(p, sizeof p, "%s/link", dir);
    unlink(p);
    CHECK("symlink", symlink("entry-03", p) == 0);
    char lb[64] = {0};
    CHECK("readlink", readlink(p, lb, sizeof lb) == 8 && !strcmp(lb, "entry-03"));
    CHECK("lstat link", lstat(p, &st2) == 0 && S_ISLNK(st2.st_mode));

    // statfs64.
    struct statfs sf;
    CHECK("statfs", statfs(dir, &sf) == 0 && sf.f_bsize > 0 && sf.f_blocks > 0 && sf.f_namelen == 255);
    struct statfs sf2;
    CHECK("fstatfs agrees", (fd = open(dir, O_RDONLY | O_DIRECTORY)) >= 0 && fstatfs(fd, &sf2) == 0 &&
                                sf2.f_blocks == sf.f_blocks && sf2.f_type == sf.f_type);
    close(fd);

    // Time.
    struct timespec t1, t2;
    CHECK("clock_gettime", clock_gettime(CLOCK_MONOTONIC, &t1) == 0 && t1.tv_nsec >= 0 && t1.tv_nsec < 1000000000);
    struct timespec req = {0, 20000000};
    nanosleep(&req, NULL);
    clock_gettime(CLOCK_MONOTONIC, &t2);
    long long us = (t2.tv_sec - t1.tv_sec) * 1000000LL + (t2.tv_nsec - t1.tv_nsec) / 1000;
    CHECK("nanosleep 20 ms", us >= 19000 && us < 500000);
    struct timeval now;
    CHECK("gettimeofday", gettimeofday(&now, NULL) == 0 && now.tv_sec > 1600000000 && now.tv_usec < 1000000);
    CHECK("time", llabs((long long)time(NULL) - now.tv_sec) <= 1);
    struct timespec res;
    CHECK("clock_getres", clock_getres(CLOCK_MONOTONIC, &res) == 0 && res.tv_sec == 0 && res.tv_nsec > 0);
    struct tms tm;
    CHECK("times", times(&tm) != (clock_t)-1);
    struct rusage ru;
    CHECK("getrusage", getrusage(RUSAGE_SELF, &ru) == 0 && ru.ru_maxrss > 0);
    struct rlimit rl;
    CHECK("getrlimit nofile", getrlimit(RLIMIT_NOFILE, &rl) == 0 && rl.rlim_cur > 0);
    struct sysinfo si;
    CHECK("sysinfo", sysinfo(&si) == 0 && si.totalram > 0 && si.mem_unit > 0 && si.uptime > 0);
    struct itimerval it = {{0, 0}, {5, 0}}, old;
    CHECK("setitimer/getitimer", setitimer(ITIMER_REAL, &it, NULL) == 0 && getitimer(ITIMER_REAL, &old) == 0 &&
                                     old.it_value.tv_sec >= 4 && old.it_value.tv_sec <= 5);
    it.it_value.tv_sec = 0;
    setitimer(ITIMER_REAL, &it, NULL);
    struct utsname u;
    CHECK("uname", uname(&u) == 0 && !strcmp(u.sysname, "Linux"));
    printf("uname machine: %s\n", u.machine);

    // Memory.
    char* m = mmap(NULL, 3 * 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK("mmap", m != MAP_FAILED);
    memset(m, 7, 3 * 4096);
    CHECK("madvise DONTNEED zeroes", madvise(m, 4096, MADV_DONTNEED) == 0 && m[0] == 0 && m[4096] == 7);
    char* m2 = mremap(m, 3 * 4096, 64 * 4096, MREMAP_MAYMOVE);
    CHECK("mremap grow", m2 != MAP_FAILED && m2[4096] == 7 && m2[2 * 4096] == 7);
    m2[63 * 4096] = 1;
    unsigned char vec[64];
    CHECK("mincore", mincore(m2, 64 * 4096, vec) == 0 && (vec[1] & 1));
    CHECK("mprotect", mprotect(m2, 4096, PROT_READ) == 0);
    CHECK("munmap", munmap(m2, 64 * 4096) == 0);
    void* fixed = mmap((void*)0x30000000, 4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE, -1, 0);
    CHECK("MAP_FIXED_NOREPLACE", fixed == (void*)0x30000000);
    void* again = mmap((void*)0x30000000, 4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE, -1, 0);
    CHECK("MAP_FIXED_NOREPLACE taken", again == MAP_FAILED && errno == EEXIST);
    void* br = sbrk(0);
    CHECK("brk grows", sbrk(1 << 20) == br && sbrk(0) == (char*)br + (1 << 20));
    FILE* maps = fopen("/proc/self/maps", "r");
    int has_stack = 0, named = 0, lines = 0;
    char line[512];
    while (maps && fgets(line, sizeof line, maps)) {
        lines++;
        unsigned lo, hi;
        int here = sscanf(line, "%x-%x", &lo, &hi) == 2 && lo <= (unsigned)(uintptr_t)&line &&
                   (unsigned)(uintptr_t)&line < hi;
        if (here) has_stack = 1;
        // bionic up to 5.1 looks for the line ending in " [stack]".
        size_t n = strlen(line);
        if (here && n > 9 && strcmp(line + n - 9, " [stack]\n") == 0) named = 1;
    }
    if (maps) fclose(maps);
    CHECK("/proc/self/maps has the stack", has_stack && lines > 3);
    CHECK("/proc/self/maps names it [stack]", named);

    // RLIMIT_AS, as 7.1's mediaextractor sets it (under nb-a32 it is kept
    // for the guest's mappings; nb-a32 itself is not limited).
    struct rlimit as = {256u << 20, 256u << 20}, back;
    CHECK("setrlimit(RLIMIT_AS)", setrlimit(RLIMIT_AS, &as) == 0);
    CHECK("getrlimit(RLIMIT_AS)", getrlimit(RLIMIT_AS, &back) == 0 && back.rlim_cur == (256u << 20));
    void* big = mmap(NULL, 512u << 20, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK("a mapping over the limit fails", big == MAP_FAILED && errno == ENOMEM);
    void* small = mmap(NULL, 1 << 20, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK("a small one works", small != MAP_FAILED);

    // As PER_LINUX32 (bionic sets it; set again here for older ones),
    // /proc/cpuinfo is the 32-bit one: FMOD Ex looks for vfp and neon.
    syscall(SYS_personality, 0x0008);
    char info[8192] = "";
    FILE* ci = fopen("/proc/cpuinfo", "r");
    size_t got = ci ? fread(info, 1, sizeof info - 1, ci) : 0;
    if (ci) fclose(ci);
    info[got] = 0;
    char* feat = strstr(info, "Features");
    char* eol = feat ? strchr(feat, '\n') : NULL;
    if (eol) *eol = 0;
    CHECK("/proc/cpuinfo: 32-bit features", feat && strstr(feat, " vfp ") && strstr(feat, " neon ") &&
                                                strstr(info, "model name") && !strstr(feat, "asimd"));
    return 0;
}
