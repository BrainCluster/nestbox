// arm32 Linux syscalls on the arm64 kernel (spec section 3.4): numbers,
// 32-bit structures, 64-bit arguments in register pairs, and guest
// pointers turned into arena addresses. What Linux's compat layer does.
#include "a32.h"

#include <errno.h>
#include <fcntl.h>
#include <linux/futex.h>
#include <linux/sched.h>
#include <linux/seccomp.h>
#include <net/if.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/epoll.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statfs.h>
#include <sys/syscall.h>
#include <sys/sysinfo.h>
#include <sys/time.h>
#include <sys/times.h>
#include <sys/uio.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

#ifndef MFD_CLOEXEC
#define MFD_CLOEXEC 1
#endif

namespace a32 {

namespace {

constexpr long KEEP = LONG_MIN;  // the call set the registers itself

inline long P(uint32_t a) { return hp(a); }
inline uint64_t pair(uint32_t lo, uint32_t hi) { return uint64_t(hi) << 32 | lo; }

struct timespec ts_in(uint32_t g) { return {rd<int32_t>(g), rd<int32_t>(g + 4)}; }
void ts_out(uint32_t g, const struct timespec& t) {
    wr<int32_t>(g, static_cast<int32_t>(t.tv_sec));
    wr<int32_t>(g + 4, static_cast<int32_t>(t.tv_nsec));
}
struct timeval tv_in(uint32_t g) { return {rd<int32_t>(g), rd<int32_t>(g + 4)}; }
void tv_out(uint32_t g, const struct timeval& t) {
    wr<int32_t>(g, static_cast<int32_t>(t.tv_sec));
    wr<int32_t>(g + 4, static_cast<int32_t>(t.tv_usec));
}

// Optional timespec argument: a host copy, or NULL.
struct TsArg {
    struct timespec t;
    long ptr;
    explicit TsArg(uint32_t g) : t{}, ptr(0) {
        if (g) {
            t = ts_in(g);
            ptr = reinterpret_cast<long>(&t);
        }
    }
};

// struct stat64 of 32-bit ARM EABI: 104 bytes.
void stat_out(uint32_t g, const struct stat& s) {
    uint8_t b[104] = {};
    auto p32 = [&](int off, uint32_t v) { memcpy(b + off, &v, 4); };
    auto p64 = [&](int off, uint64_t v) { memcpy(b + off, &v, 8); };
    p64(0, s.st_dev);
    p32(12, static_cast<uint32_t>(s.st_ino));
    p32(16, s.st_mode);
    p32(20, s.st_nlink);
    p32(24, root_owner ? 0 : s.st_uid);
    p32(28, root_owner ? 0 : s.st_gid);
    p64(32, s.st_rdev);
    p64(48, s.st_size);
    p32(56, s.st_blksize);
    p64(64, s.st_blocks);
    p32(72, s.st_atim.tv_sec);
    p32(76, s.st_atim.tv_nsec);
    p32(80, s.st_mtim.tv_sec);
    p32(84, s.st_mtim.tv_nsec);
    p32(88, s.st_ctim.tv_sec);
    p32(92, s.st_ctim.tv_nsec);
    p64(96, s.st_ino);
    memcpy(g2h(g), b, sizeof b);
}

long fstatat_g(int dirfd, uint32_t path, uint32_t out, int flags) {
    struct stat s;
    // fstat is fstatat(fd, "", AT_EMPTY_PATH): older kernels want "", not NULL.
    std::string hpth = path ? host_path(path) : std::string();
    long r = raw(__NR_newfstatat, dirfd, reinterpret_cast<long>(hpth.c_str()), reinterpret_cast<long>(&s), flags);
    if (r == 0) stat_out(out, s);
    return r;
}

// struct statfs64 (EABI): 84 bytes, padded to 88. The old struct statfs: 64.
void statfs_out(uint32_t g, const struct statfs& s, bool is64) {
    uint8_t b[88] = {};
    auto p32 = [&](int off, uint32_t v) { memcpy(b + off, &v, 4); };
    auto p64 = [&](int off, uint64_t v) { memcpy(b + off, &v, 8); };
    p32(0, s.f_type);
    p32(4, s.f_bsize);
    if (is64) {
        p64(8, s.f_blocks);
        p64(16, s.f_bfree);
        p64(24, s.f_bavail);
        p64(32, s.f_files);
        p64(40, s.f_ffree);
        memcpy(b + 48, &s.f_fsid, 8);
        p32(56, s.f_namelen);
        p32(60, s.f_frsize);
        p32(64, s.f_flags);
        memcpy(g2h(g), b, 84);
    } else {
        p32(8, s.f_blocks);
        p32(12, s.f_bfree);
        p32(16, s.f_bavail);
        p32(20, s.f_files);
        p32(24, s.f_ffree);
        memcpy(b + 28, &s.f_fsid, 8);
        p32(36, s.f_namelen);
        p32(40, s.f_frsize);
        p32(44, s.f_flags);
        memcpy(g2h(g), b, 64);
    }
}

void rusage_out(uint32_t g, const struct rusage& r) {
    if (!g) return;
    tv_out(g, r.ru_utime);
    tv_out(g + 8, r.ru_stime);
    const long* rest = &r.ru_maxrss;
    for (int i = 0; i < 14; i++) wr<int32_t>(g + 16 + 4 * i, static_cast<int32_t>(rest[i]));
}

struct Iov {
    std::vector<struct iovec> v;
    bool ok = true;
    Iov(uint32_t g, uint32_t n) {
        if (n > 1024) {
            ok = false;
            return;
        }
        v.resize(n);
        for (uint32_t i = 0; i < n; i++) {
            v[i].iov_base = reinterpret_cast<void*>(P(rd<uint32_t>(g + 8 * i)));
            v[i].iov_len = rd<uint32_t>(g + 8 * i + 4);
        }
    }
    long ptr() { return reinterpret_cast<long>(v.data()); }
};

// The guest's RLIMIT_AS (Space::as_cur): kept by nb-a32, see a32.h.
long get_guest_as(struct rlimit* l) {
    std::lock_guard g(space.lock);
    l->rlim_cur = space.as_cur == UINT64_MAX ? RLIM_INFINITY : space.as_cur;
    l->rlim_max = space.as_max == UINT64_MAX ? RLIM_INFINITY : space.as_max;
    return 0;
}

long set_guest_as(const struct rlimit& l) {
    uint64_t cur = l.rlim_cur == RLIM_INFINITY ? UINT64_MAX : l.rlim_cur;
    uint64_t max = l.rlim_max == RLIM_INFINITY ? UINT64_MAX : l.rlim_max;
    if (cur > max) return -EINVAL;
    // Raising the hard limit needs privilege, which the shim's guest root
    // stands for: allowed.
    std::lock_guard g(space.lock);
    space.as_cur = cur;
    space.as_max = max;
    return 0;
}

// /proc views nb-a32 must give itself: the guest's maps and auxv.
bool is_self_proc(const char* p, const char* leaf) {
    std::string s = p;
    std::string pid = std::to_string(raw(__NR_getpid)), tid = std::to_string(raw(__NR_gettid));
    for (const std::string& pre : {std::string("/proc/self/"), std::string("/proc/thread-self/"), "/proc/" + pid + "/",
                                   "/proc/" + tid + "/", "/proc/" + pid + "/task/" + tid + "/", "/proc/self/task/" + tid + "/"})
        if (s == pre + leaf) return true;
    return false;
}

// The guest's personality type (personality(2), low byte), emulated: the
// host process keeps its own (case 136).
static std::atomic<uint32_t> guest_personality{0};
constexpr uint32_t PER_LINUX32_TYPE = 0x0008;

// /proc/cpuinfo as an arm64 kernel shows it to a PER_LINUX32 process
// (arch/arm64/kernel/cpuinfo.c, c_show): a model name line and the 32-bit
// feature names. Programs of Android 4.4's time look for "vfp"/"neon" in
// it (FMOD Ex will not start without them). Made from the host's; a kernel
// without 32-bit support (the F6) cannot show it itself. The processor is an
// ARMv7, with the "Processor" line of 32-bit kernels, as the shim shows it to
// native programs (nb-shim's cpuinfo.rs says why).
static std::string compat_cpuinfo(const std::string& host) {
    std::string out = "Processor\t: ARMv7 Processor rev 1 (v7l)\n";
    size_t pos = 0;
    auto field = [](const std::string& line) {
        size_t c = line.find(':');
        return c == std::string::npos ? std::string() : line.substr(c + 1 + (c + 1 < line.size() && line[c + 1] == ' '));
    };
    while (pos < host.size()) {
        size_t end = host.find('\n', pos);
        if (end == std::string::npos) end = host.size();
        std::string line = host.substr(pos, end - pos);
        pos = end + 1;
        if (line.rfind("processor", 0) == 0) {
            out += line + '\n';
            // The revision is in a later line of the same block.
            size_t rev = host.find("CPU revision", pos), next = host.find("processor", pos);
            std::string r = rev != std::string::npos && (next == std::string::npos || rev < next)
                                ? field(host.substr(rev, host.find('\n', rev) - rev)) : "0";
            out += "model name\t: ARMv7 Processor rev " + r + " (v7l)\n";
        } else if (line.rfind("Features", 0) == 0) {
            std::string f = " " + field(line) + " ", feat = "Features\t: half thumb fastmult";
            auto has = [&](const char* n) { return f.find(std::string(" ") + n + " ") != std::string::npos; };
            if (has("fp")) feat += " vfp";
            feat += " edsp";
            if (has("asimd")) feat += " neon";
            if (has("fp")) feat += " vfpv3";
            feat += " tls";
            if (has("fp")) feat += " vfpv4";
            feat += " idiva idivt";
            if (has("fp")) feat += " vfpd32";
            feat += " lpae";
            for (const char* n : {"evtstrm", "aes", "pmull", "sha1", "sha2", "crc32"})
                if (has(n)) feat += std::string(" ") + n;
            out += feat + '\n';
        } else if (line.rfind("CPU architecture", 0) == 0) {
            out += "CPU architecture: 7\n";
        } else if (line.rfind("Processor", 0) == 0 || line.rfind("model name", 0) == 0) {
            // Older arm64 kernels' first line ("Processor : AArch64 ..."),
            // replaced by the model name above.
        } else {
            out += line + '\n';
        }
    }
    return out;
}

long open_g(int dirfd, uint32_t path, int flags, int mode) {
    const char* gp = static_cast<const char*>(g2h(path));
    if (guest_personality.load() == PER_LINUX32_TYPE && strcmp(gp, "/proc/cpuinfo") == 0) {
        long hfd = raw(__NR_openat, AT_FDCWD, reinterpret_cast<long>("/proc/cpuinfo"), O_RDONLY | O_CLOEXEC);
        if (hfd < 0) return hfd;
        std::string host;
        char buf[4096];
        for (long n; (n = raw(__NR_read, hfd, reinterpret_cast<long>(buf), sizeof buf)) > 0;) host.append(buf, n);
        raw(__NR_close, hfd);
        std::string out = compat_cpuinfo(host);
        long fd = raw(__NR_memfd_create, reinterpret_cast<long>("cpuinfo"), (flags & O_CLOEXEC) ? MFD_CLOEXEC : 0);
        if (fd < 0) return fd;
        raw(__NR_write, fd, reinterpret_cast<long>(out.data()), out.size());
        raw(__NR_lseek, fd, 0, SEEK_SET);
        return fd;
    }
    if (is_self_proc(gp, "maps")) {
        long fd = guest_maps_fd();
        if (fd >= 0 && (flags & O_CLOEXEC)) raw(__NR_fcntl, fd, F_SETFD, FD_CLOEXEC);
        return fd;
    }
    if (is_self_proc(gp, "auxv")) {
        long fd = raw(__NR_memfd_create, reinterpret_cast<long>("auxv"), (flags & O_CLOEXEC) ? MFD_CLOEXEC : 0);
        if (fd < 0) return fd;
        raw(__NR_write, fd, reinterpret_cast<long>(guest_auxv.data()), guest_auxv.size() * 4);
        raw(__NR_lseek, fd, 0, SEEK_SET);
        return fd;
    }
    if (is_self_proc(gp, "stat")) {
        // The host's, with the guest's stack as `startstack` (field 28):
        // bionic looks for the mapping that holds it (pthread_getattr_np of
        // the main thread, which ART calls). Fields count from the last ')'.
        long hfd = raw(__NR_openat, AT_FDCWD, reinterpret_cast<long>("/proc/self/stat"), O_RDONLY | O_CLOEXEC);
        if (hfd < 0) return hfd;
        char buf[2048];
        long n = raw(__NR_read, hfd, reinterpret_cast<long>(buf), sizeof buf - 1);
        raw(__NR_close, hfd);
        if (n <= 0) return n < 0 ? n : -EIO;
        std::string s(buf, n), out;
        size_t close = s.rfind(')');
        if (close == std::string::npos) return -EIO;
        out = s.substr(0, close + 1);
        size_t pos = close + 1;
        // Each field is at least one byte, so the loop always advances (and
        // there are 52 fields at most).
        for (int field = 3; pos < s.size() && field < 64; field++) {
            size_t sp = s.find_first_not_of(" \n", pos);
            if (sp == std::string::npos) break;
            size_t end = s.find_first_of(" \n", sp);
            if (end == std::string::npos) end = s.size();
            out += ' ';
            out += field == 28 ? std::to_string(guest_start_stack) : s.substr(sp, end - sp);
            pos = end;
        }
        out += '\n';
        long fd = raw(__NR_memfd_create, reinterpret_cast<long>("stat"), (flags & O_CLOEXEC) ? MFD_CLOEXEC : 0);
        if (fd < 0) return fd;
        raw(__NR_write, fd, reinterpret_cast<long>(out.data()), out.size());
        raw(__NR_lseek, fd, 0, SEEK_SET);
        return fd;
    }
    std::string p = host_path(path);
    return safe(__NR_openat, dirfd, reinterpret_cast<long>(p.c_str()), flags, mode);
}

// ---------------------------------------------------------------------------
// ioctl: the guest's devices are the shim's; what reaches the kernel is
// terminals, sockets and plain files (spec section 3.4.1).

long ioctl_g(int fd, uint32_t cmd, uint32_t arg) {
    // Numeric-argument terminal calls.
    switch (cmd) {
    case TCSBRK: case TCXONC: case TCFLSH: case TIOCSCTTY: case TCSBRKP: case FIOCLEX: case FIONCLEX:
    case TIOCNOTTY: case TIOCEXCL: case TIOCNXCL:
        return raw(__NR_ioctl, fd, cmd, arg);
    }
    // struct ifreq: 32 bytes here, 40 on arm64 (the union holds a pointer).
    if ((cmd & 0xff00) == 0x8900 && cmd != SIOCGIFCONF) {
        struct ifreq r;
        memset(&r, 0, sizeof r);
        memcpy(&r, g2h(arg), 32);
        long res = raw(__NR_ioctl, fd, cmd, reinterpret_cast<long>(&r));
        memcpy(g2h(arg), &r, 32);
        return res;
    }
    if (cmd == SIOCGIFCONF) {
        int len = rd<int32_t>(arg);
        uint32_t buf = rd<uint32_t>(arg + 4);
        int n = len / 32;
        std::vector<struct ifreq> v(n > 0 ? n : 0);
        struct ifconf c;
        c.ifc_len = n * sizeof(struct ifreq);
        c.ifc_req = buf ? v.data() : nullptr;
        long res = raw(__NR_ioctl, fd, cmd, reinterpret_cast<long>(&c));
        if (res) return res;
        int got = c.ifc_len / sizeof(struct ifreq);
        for (int i = 0; buf && i < got; i++) memcpy(g2h(buf + 32 * i), &v[i], 32);
        wr<int32_t>(arg, got * 32);
        return 0;
    }
    if ((cmd & 0xff00) == 0x5400 || _IOC_SIZE(cmd)) return safe(__NR_ioctl, fd, cmd, P(arg));
    return raw(__NR_ioctl, fd, cmd, arg);
}

// fcntl: struct flock (32-bit offsets) for F_GETLK/F_SETLK/F_SETLKW; the
// *64 variants use the arm64 layout already.
long fcntl_g(int fd, uint32_t cmd, uint32_t arg) {
    switch (cmd) {
    case 5: case 6: case 7: {  // F_GETLK, F_SETLK, F_SETLKW (struct flock: 2 shorts, 3 ints)
        struct flock l{};
        l.l_type = rd<int16_t>(arg);
        l.l_whence = rd<int16_t>(arg + 2);
        l.l_start = rd<int32_t>(arg + 4);
        l.l_len = rd<int32_t>(arg + 8);
        l.l_pid = rd<int32_t>(arg + 12);
        long r = safe(__NR_fcntl, fd, cmd, reinterpret_cast<long>(&l));
        if (r == 0 && cmd == 5) {
            wr<int16_t>(arg, l.l_type);
            wr<int16_t>(arg + 2, l.l_whence);
            wr<int32_t>(arg + 4, static_cast<int32_t>(l.l_start));
            wr<int32_t>(arg + 8, static_cast<int32_t>(l.l_len));
            wr<int32_t>(arg + 12, l.l_pid);
        }
        return r;
    }
    case 12: return raw(__NR_fcntl, fd, F_GETLK, P(arg));
    case 13: return raw(__NR_fcntl, fd, F_SETLK, P(arg));
    case 14: return safe(__NR_fcntl, fd, F_SETLKW, P(arg));
    case 15: case 16: case 36: case 37: case 38:  // F_SETOWN_EX, F_GETOWN_EX, F_OFD_*: same layout
        return safe(__NR_fcntl, fd, cmd, P(arg));
    default:
        return raw(__NR_fcntl, fd, cmd, arg);
    }
}

// ---------------------------------------------------------------------------
// Sockets: msghdr { name, namelen, iov, iovlen, control, controllen, flags }
// (28 bytes); cmsghdr { len, level, type } with 4-byte alignment here and
// 8-byte on arm64.

constexpr uint32_t CMSG32_HDR = 12;
inline uint32_t cmsg32_align(uint32_t n) { return (n + 3) & ~3u; }

struct Msg {
    struct msghdr h{};
    std::unique_ptr<Iov> iov;
    std::vector<uint8_t> control;
    uint32_t g;
    bool ok = true;

    Msg(uint32_t gm, bool sending) : g(gm) {
        h.msg_name = reinterpret_cast<void*>(P(rd<uint32_t>(g)));
        h.msg_namelen = rd<uint32_t>(g + 4);
        iov = std::make_unique<Iov>(rd<uint32_t>(g + 8), rd<uint32_t>(g + 12));
        ok = iov->ok;
        h.msg_iov = iov->v.data();
        h.msg_iovlen = iov->v.size();
        uint32_t ctl = rd<uint32_t>(g + 16), ctl_len = rd<uint32_t>(g + 20);
        h.msg_flags = rd<int32_t>(g + 24);
        if (!ctl || !ctl_len) return;
        if (sending) {
            // Convert each guest cmsg to the host layout.
            uint32_t pos = 0;
            while (pos + CMSG32_HDR <= ctl_len) {
                uint32_t len = rd<uint32_t>(ctl + pos);
                if (len < CMSG32_HDR || pos + len > ctl_len) break;
                uint32_t data_len = len - CMSG32_HDR;
                size_t at = control.size();
                control.resize(at + CMSG_SPACE(data_len));
                auto* c = reinterpret_cast<struct cmsghdr*>(control.data() + at);
                c->cmsg_len = CMSG_LEN(data_len);
                c->cmsg_level = rd<int32_t>(ctl + pos + 4);
                c->cmsg_type = rd<int32_t>(ctl + pos + 8);
                memcpy(CMSG_DATA(c), g2h(ctl + pos + CMSG32_HDR), data_len);
                pos += cmsg32_align(len);
            }
        } else {
            control.resize(ctl_len * 2 + 64);
        }
        h.msg_control = control.empty() ? nullptr : control.data();
        h.msg_controllen = control.size();
    }

    // After recvmsg: the host's cmsgs back into the guest's buffer.
    void finish_recv() {
        uint32_t ctl = rd<uint32_t>(g + 16), ctl_len = rd<uint32_t>(g + 20);
        uint32_t pos = 0;
        int flags = h.msg_flags;
        if (ctl && ctl_len && h.msg_control) {
            for (struct cmsghdr* c = CMSG_FIRSTHDR(&h); c; c = CMSG_NXTHDR(&h, c)) {
                uint32_t data_len = c->cmsg_len - CMSG_LEN(0);
                uint32_t len = CMSG32_HDR + data_len;
                if (pos + len > ctl_len) {
                    flags |= MSG_CTRUNC;
                    // Received descriptors that do not fit would leak.
                    if (c->cmsg_level == SOL_SOCKET && c->cmsg_type == SCM_RIGHTS)
                        for (uint32_t i = 0; i < data_len / 4; i++) close(reinterpret_cast<int*>(CMSG_DATA(c))[i]);
                    continue;
                }
                wr<uint32_t>(ctl + pos, len);
                wr<int32_t>(ctl + pos + 4, c->cmsg_level);
                wr<int32_t>(ctl + pos + 8, c->cmsg_type);
                memcpy(g2h(ctl + pos + CMSG32_HDR), CMSG_DATA(c), data_len);
                pos += cmsg32_align(len);
            }
        }
        wr<uint32_t>(g + 20, pos);
        wr<uint32_t>(g + 4, h.msg_namelen);
        wr<int32_t>(g + 24, flags);
    }
};

long sockopt_g(bool set, int fd, int level, int name, uint32_t val, uint32_t len) {
    if (level == SOL_SOCKET && (name == SO_RCVTIMEO || name == SO_SNDTIMEO)) {
        struct timeval t{};
        if (set) {
            t = tv_in(val);
            return raw(__NR_setsockopt, fd, level, name, reinterpret_cast<long>(&t), sizeof t);
        }
        socklen_t l = sizeof t;
        long r = raw(__NR_getsockopt, fd, level, name, reinterpret_cast<long>(&t), reinterpret_cast<long>(&l));
        if (r == 0) {
            tv_out(val, t);
            wr<uint32_t>(len, 8);
        }
        return r;
    }
    if (set) return raw(__NR_setsockopt, fd, level, name, P(val), len);
    return raw(__NR_getsockopt, fd, level, name, P(val), P(len));
}

// struct itimerspec / itimerval: two timespecs / timevals.
long itimerspec_call(long nr, long a, long b, uint32_t newv, uint32_t oldv) {
    struct itimerspec n, o;
    if (newv) {
        n.it_interval = ts_in(newv);
        n.it_value = ts_in(newv + 8);
    }
    long r = raw(nr, a, b, newv ? reinterpret_cast<long>(&n) : 0, oldv ? reinterpret_cast<long>(&o) : 0);
    if (r == 0 && oldv) {
        ts_out(oldv, o.it_interval);
        ts_out(oldv + 8, o.it_value);
    }
    return r;
}

long gettime_g(long nr, long id, uint32_t out) {
    struct itimerspec o;
    long r = raw(nr, id, reinterpret_cast<long>(&o));
    if (r == 0) {
        ts_out(out, o.it_interval);
        ts_out(out + 8, o.it_value);
    }
    return r;
}

long uid16(long v) { return v > 0xfffe ? 0xfffe : v; }
long from16(uint32_t v) { return (v & 0xffff) == 0xffff ? -1 : long(v & 0xffff); }

long getdents_old(int fd, uint32_t buf, uint32_t count) {
    // struct linux_dirent { u32 ino; u32 off; u16 reclen; char name[]; ... type }
    std::vector<uint8_t> tmp(count);
    long n = raw(__NR_getdents64, fd, reinterpret_cast<long>(tmp.data()), count);
    if (n <= 0) return n;
    uint32_t out = 0;
    for (long pos = 0; pos < n;) {
        uint64_t ino, off;
        uint16_t reclen;
        memcpy(&ino, &tmp[pos], 8);
        memcpy(&off, &tmp[pos + 8], 8);
        memcpy(&reclen, &tmp[pos + 16], 2);
        uint8_t type = tmp[pos + 18];
        const char* name = reinterpret_cast<const char*>(&tmp[pos + 19]);
        size_t nl = strlen(name);
        uint32_t rl = (10 + nl + 2 + 3) & ~3u;
        if (out + rl > count) {
            raw(__NR_lseek, fd, static_cast<long>(off), SEEK_SET);  // the rest next time (approximate)
            break;
        }
        wr<uint32_t>(buf + out, static_cast<uint32_t>(ino));
        wr<uint32_t>(buf + out + 4, static_cast<uint32_t>(off));
        wr<uint16_t>(buf + out + 8, static_cast<uint16_t>(rl));
        memcpy(g2h(buf + out + 10), name, nl + 1);
        wr<uint8_t>(buf + out + rl - 1, type);
        out += rl;
        pos += reclen;
    }
    return out;
}

long sigevent_timer_create(int clk, uint32_t sev, uint32_t id) {
    // struct sigevent: sigval (4 here, 8 on arm64), signo, notify, then
    // the union (tid for SIGEV_THREAD_ID).
    struct sigevent h;
    memset(&h, 0, sizeof h);
    if (sev) {
        h.sigev_value.sival_ptr = reinterpret_cast<void*>(uint64_t(rd<uint32_t>(sev)));
        h.sigev_signo = rd<int32_t>(sev + 4);
        h.sigev_notify = rd<int32_t>(sev + 8);
        h._sigev_un._tid = rd<int32_t>(sev + 12);
    }
    return raw(__NR_timer_create, clk, sev ? reinterpret_cast<long>(&h) : 0, P(id));
}

}  // namespace

// ---------------------------------------------------------------------------

long syscall32(Thread* t, uint32_t nr, std::array<uint32_t, 16>& R) {
    uint32_t a = R[0], b = R[1], c = R[2], d = R[3], e = R[4], f = R[5];
    int ia = static_cast<int32_t>(a);
    switch (nr) {
    case 0: return -EINTR;  // restart_syscall: nb-a32 restarts calls itself
    case 1: thread_exit(ia);
    case 248: raw(__NR_exit_group, ia); __builtin_unreachable();
    case 2: return sys_fork(false);
    case 190: return sys_fork(true);
    case 120: return sys_clone(a, b, c, d, e);
    case 11: return sys_execve(a, b, c);

    // Files.
    case 3: return safe(__NR_read, ia, P(b), c);
    case 4: return safe(__NR_write, ia, P(b), c);
    case 5: return open_g(AT_FDCWD, a, b, c);
    case 322: return open_g(ia, b, c, d);
    case 6: return raw(__NR_close, ia);
    case 8: return open_g(AT_FDCWD, a, O_CREAT | O_WRONLY | O_TRUNC, b);
    case 9: { auto p1 = host_path(a), p2 = host_path(b); return raw(__NR_linkat, AT_FDCWD, (long)p1.c_str(), AT_FDCWD, (long)p2.c_str(), 0); }
    case 330: { auto p1 = host_path(b), p2 = host_path(d); return raw(__NR_linkat, ia, (long)p1.c_str(), int32_t(c), (long)p2.c_str(), e); }
    case 10: { auto p = host_path(a); return raw(__NR_unlinkat, AT_FDCWD, (long)p.c_str(), 0); }
    case 40: { auto p = host_path(a); return raw(__NR_unlinkat, AT_FDCWD, (long)p.c_str(), AT_REMOVEDIR); }
    case 328: { auto p = host_path(b); return raw(__NR_unlinkat, ia, (long)p.c_str(), c); }
    case 12: { auto p = host_path(a); return raw(__NR_chdir, (long)p.c_str()); }
    case 133: return raw(__NR_fchdir, ia);
    case 61: { auto p = host_path(a); return raw(__NR_chroot, (long)p.c_str()); }
    case 14: { auto p = host_path(a); return raw(__NR_mknodat, AT_FDCWD, (long)p.c_str(), b, c); }
    case 324: { auto p = host_path(b); return raw(__NR_mknodat, ia, (long)p.c_str(), c, d); }
    case 15: { auto p = host_path(a); return raw(__NR_fchmodat, AT_FDCWD, (long)p.c_str(), b); }
    case 333: { auto p = host_path(b); return raw(__NR_fchmodat, ia, (long)p.c_str(), c); }
    case 94: return raw(__NR_fchmod, ia, b);
    case 16: { auto p = host_path(a); return raw(__NR_fchownat, AT_FDCWD, (long)p.c_str(), from16(b), from16(c), AT_SYMLINK_NOFOLLOW); }
    case 182: { auto p = host_path(a); return raw(__NR_fchownat, AT_FDCWD, (long)p.c_str(), from16(b), from16(c), 0); }
    case 95: return raw(__NR_fchown, ia, from16(b), from16(c));
    case 198: { auto p = host_path(a); return raw(__NR_fchownat, AT_FDCWD, (long)p.c_str(), int32_t(b), int32_t(c), AT_SYMLINK_NOFOLLOW); }
    case 212: { auto p = host_path(a); return raw(__NR_fchownat, AT_FDCWD, (long)p.c_str(), int32_t(b), int32_t(c), 0); }
    case 207: return raw(__NR_fchown, ia, int32_t(b), int32_t(c));
    case 325: { auto p = host_path(b); return raw(__NR_fchownat, ia, (long)p.c_str(), int32_t(c), int32_t(d), e); }
    // lseek: an arm64 kernel checks overflow against its 64-bit off_t, so a
    // 32-bit caller gets the low word of a large offset, not EOVERFLOW.
    case 19: return raw(__NR_lseek, ia, int32_t(b), c);
    case 140: {  // _llseek(fd, hi, lo, result, whence)
        long r = raw(__NR_lseek, ia, static_cast<long>(pair(c, b)), e);
        if (r < 0) return r;
        wr<int64_t>(d, r);
        return 0;
    }
    case 180: return safe(__NR_pread64, ia, P(b), c, static_cast<long>(pair(e, f)));
    case 181: return safe(__NR_pwrite64, ia, P(b), c, static_cast<long>(pair(e, f)));
    case 376: case 377: {  // process_vm_readv/writev (the shim reads a peer's process state)
        Iov local(b, c), remote(d, e);
        if (!local.ok || !remote.ok) return -EINVAL;
        // A peer that runs under nb-a32 too keeps its guest memory in its
        // arena; any other peer (native 32-bit) uses the addresses as they are.
        char link[4096];
        std::string proc = "/proc/" + std::to_string(ia) + "/exe";
        long n = raw(__NR_readlinkat, AT_FDCWD, reinterpret_cast<long>(proc.c_str()), reinterpret_cast<long>(link),
                     sizeof link - 1);
        // (Iov made host pointers: arena addresses, NULL kept.)
        if (n <= 0 || std::string(link, n) != self_exe)
            for (auto& v : remote.v)
                if (v.iov_base) v.iov_base = reinterpret_cast<void*>(reinterpret_cast<uint64_t>(v.iov_base) - ARENA);
        return safe(nr == 376 ? __NR_process_vm_readv : __NR_process_vm_writev, ia, local.ptr(), c, remote.ptr(), e, f);
    }
    case 145: case 146: case 361: case 362: case 392: case 393: {
        Iov v(b, c);
        if (!v.ok) return -EINVAL;
        switch (nr) {
        case 145: return safe(__NR_readv, ia, v.ptr(), c);
        case 146: return safe(__NR_writev, ia, v.ptr(), c);
        case 361: return safe(__NR_preadv, ia, v.ptr(), c, d, e);
        case 362: return safe(__NR_pwritev, ia, v.ptr(), c, d, e);
        case 392: return safe(__NR_preadv2, ia, v.ptr(), c, d, e, f);
        default: return safe(__NR_pwritev2, ia, v.ptr(), c, d, e, f);
        }
    }
    case 343: { Iov v(b, c); return v.ok ? safe(__NR_vmsplice, ia, v.ptr(), c, d) : -EINVAL; }
    case 340: return safe(__NR_splice, ia, P(b), int32_t(c), P(d), e, f);
    case 342: return safe(__NR_tee, ia, int32_t(b), c, d);
    case 187: {  // sendfile with a 32-bit offset
        int64_t off = c ? rd<int32_t>(c) : 0;
        long r = safe(__NR_sendfile, ia, int32_t(b), c ? reinterpret_cast<long>(&off) : 0, d);
        if (c && r >= 0) wr<int32_t>(c, static_cast<int32_t>(off));
        return r;
    }
    case 239: return safe(__NR_sendfile, ia, int32_t(b), P(c), d);
    case 391: return raw(__NR_copy_file_range, ia, P(b), int32_t(c), P(d), e, f);
    case 41: return raw(__NR_dup, ia);
    case 63:
        if (a == b) return raw(__NR_fcntl, ia, F_GETFD) < 0 ? -EBADF : ia;
        return raw(__NR_dup3, ia, int32_t(b), 0);
    case 358: return raw(__NR_dup3, ia, int32_t(b), c);
    case 42: return raw(__NR_pipe2, P(a), 0);
    case 359: return raw(__NR_pipe2, P(a), b);
    case 54: return ioctl_g(ia, b, c);
    case 55: case 221: return fcntl_g(ia, b, c);
    case 143: return safe(__NR_flock, ia, b);
    case 36: return raw(__NR_sync);
    case 118: return raw(__NR_fsync, ia);
    case 148: return raw(__NR_fdatasync, ia);
    case 373: return raw(__NR_syncfs, ia);
    case 92: { auto p = host_path(a); return raw(__NR_truncate, (long)p.c_str(), int32_t(b)); }
    case 93: return raw(__NR_ftruncate, ia, int32_t(b));
    case 193: { auto p = host_path(a); return raw(__NR_truncate, (long)p.c_str(), static_cast<long>(pair(c, d))); }
    case 194: return raw(__NR_ftruncate, ia, static_cast<long>(pair(c, d)));
    case 225: return raw(__NR_readahead, ia, static_cast<long>(pair(c, d)), e);
    case 270: return raw(__NR_fadvise64, ia, static_cast<long>(pair(c, d)), static_cast<long>(pair(e, f)), b);
    case 341: return raw(__NR_sync_file_range, ia, static_cast<long>(pair(c, d)), static_cast<long>(pair(e, f)), b);
    case 352: return raw(__NR_fallocate, ia, b, static_cast<long>(pair(c, d)), static_cast<long>(pair(e, f)));
    case 195: return fstatat_g(AT_FDCWD, a, b, 0);
    case 196: return fstatat_g(AT_FDCWD, a, b, AT_SYMLINK_NOFOLLOW);
    case 197: return fstatat_g(ia, 0, b, AT_EMPTY_PATH);
    case 327: return fstatat_g(ia, b, c, d);
    case 397: { auto p = host_path(b); return raw(__NR_statx, ia, (long)p.c_str(), c, d, P(e)); }
    case 99: case 266: {
        auto p = host_path(a);
        struct statfs s;
        long r = raw(__NR_statfs, (long)p.c_str(), reinterpret_cast<long>(&s));
        if (r == 0) statfs_out(nr == 266 ? c : b, s, nr == 266);
        return r;
    }
    case 100: case 267: {
        struct statfs s;
        long r = raw(__NR_fstatfs, ia, reinterpret_cast<long>(&s));
        if (r == 0) statfs_out(nr == 267 ? c : b, s, nr == 267);
        return r;
    }
    case 33: { auto p = host_path(a); return raw(__NR_faccessat, AT_FDCWD, (long)p.c_str(), b); }
    case 334: { auto p = host_path(b); return raw(__NR_faccessat, ia, (long)p.c_str(), c); }
    case 439: { auto p = host_path(b); return raw(439 /* faccessat2 */, ia, (long)p.c_str(), c, d); }
    case 85: case 332: {
        uint32_t path = nr == 85 ? a : b, buf = nr == 85 ? b : c, size = nr == 85 ? c : d;
        int dirfd = nr == 85 ? AT_FDCWD : ia;
        if (!root.empty() && is_self_proc(static_cast<const char*>(g2h(path)), "exe")) {
            extern std::string guest_exe;
            size_t n = std::min<size_t>(guest_exe.size(), size);
            memcpy(g2h(buf), guest_exe.data(), n);
            return n;
        }
        auto p = host_path(path);
        return raw(__NR_readlinkat, dirfd, (long)p.c_str(), P(buf), size);
    }
    case 83: { auto p1 = host_path(a), p2 = host_path(b); return raw(__NR_symlinkat, (long)p1.c_str(), AT_FDCWD, (long)p2.c_str()); }
    case 331: { auto p1 = host_path(a), p2 = host_path(c); return raw(__NR_symlinkat, (long)p1.c_str(), int32_t(b), (long)p2.c_str()); }
    case 38: { auto p1 = host_path(a), p2 = host_path(b); return raw(__NR_renameat, AT_FDCWD, (long)p1.c_str(), AT_FDCWD, (long)p2.c_str()); }
    case 329: { auto p1 = host_path(b), p2 = host_path(d); return raw(__NR_renameat, ia, (long)p1.c_str(), int32_t(c), (long)p2.c_str()); }
    case 382: { auto p1 = host_path(b), p2 = host_path(d); return raw(__NR_renameat2, ia, (long)p1.c_str(), int32_t(c), (long)p2.c_str(), e); }
    case 39: { auto p = host_path(a); return raw(__NR_mkdirat, AT_FDCWD, (long)p.c_str(), b); }
    case 323: { auto p = host_path(b); return raw(__NR_mkdirat, ia, (long)p.c_str(), c); }
    case 217: return raw(__NR_getdents64, ia, P(b), c);
    case 141: return getdents_old(ia, b, c);
    case 183: {
        char buf[4096];
        long r = raw(__NR_getcwd, reinterpret_cast<long>(buf), sizeof buf);
        if (r < 0) return r;
        std::string s = buf;
        if (!root.empty() && s.compare(0, root.size(), root) == 0) s = s.substr(root.size());
        if (s.empty()) s = "/";
        if (s.size() + 1 > b) return -ERANGE;
        memcpy(g2h(a), s.c_str(), s.size() + 1);
        return s.size() + 1;
    }
    case 60: return raw(__NR_umask, a);
    case 269: case 326: {  // utimes, futimesat: timeval[2]
        uint32_t path = nr == 269 ? a : b, tv = nr == 269 ? b : c;
        int dirfd = nr == 269 ? AT_FDCWD : ia;
        auto p = host_path(path);
        struct timespec ts[2];
        if (tv) {
            for (int i = 0; i < 2; i++) {
                struct timeval v = tv_in(tv + 8 * i);
                ts[i] = {v.tv_sec, v.tv_usec * 1000};
            }
        }
        return raw(__NR_utimensat, dirfd, (long)p.c_str(), tv ? reinterpret_cast<long>(ts) : 0, 0);
    }
    case 348: {
        std::string p = b ? host_path(b) : std::string();
        struct timespec ts[2];
        if (c) {
            ts[0] = ts_in(c);
            ts[1] = ts_in(c + 8);
        }
        return raw(__NR_utimensat, ia, b ? (long)p.c_str() : 0, c ? reinterpret_cast<long>(ts) : 0, d);
    }
    // Extended attributes: names and values are bytes.
    case 226: case 227: case 229: case 230: case 232: case 233: case 235: case 236: {
        auto p = host_path(a);
        static const std::map<uint32_t, long> m = {{226, __NR_setxattr}, {227, __NR_lsetxattr}, {229, __NR_getxattr},
                                                   {230, __NR_lgetxattr}, {232, __NR_listxattr}, {233, __NR_llistxattr},
                                                   {235, __NR_removexattr}, {236, __NR_lremovexattr}};
        return raw(m.at(nr), (long)p.c_str(), P(b), P(c), d, e);
    }
    case 228: return raw(__NR_fsetxattr, ia, P(b), P(c), d, e);
    case 231: return raw(__NR_fgetxattr, ia, P(b), P(c), d);
    case 234: return raw(__NR_flistxattr, ia, P(b), c);
    case 237: return raw(__NR_fremovexattr, ia, P(b));
    case 316: return raw(__NR_inotify_init1, 0);
    case 360: return raw(__NR_inotify_init1, a);
    case 317: { auto p = host_path(b); return raw(__NR_inotify_add_watch, ia, (long)p.c_str(), c); }
    case 318: return raw(__NR_inotify_rm_watch, ia, b);
    case 385: return raw(__NR_memfd_create, P(a), b);
    case 384: return safe(__NR_getrandom, P(a), b, c);
    case 21: {
        auto p1 = host_path(a), p2 = host_path(b);
        return raw(__NR_mount, a ? (long)p1.c_str() : 0, (long)p2.c_str(), P(c), d, P(e));
    }
    case 22: { auto p = host_path(a); return raw(__NR_umount2, (long)p.c_str(), 0); }
    case 52: { auto p = host_path(a); return raw(__NR_umount2, (long)p.c_str(), b); }
    case 218: { auto p1 = host_path(a), p2 = host_path(b); return raw(__NR_pivot_root, (long)p1.c_str(), (long)p2.c_str()); }
    case 87: { auto p = host_path(a); return raw(__NR_swapon, (long)p.c_str(), b); }
    case 115: { auto p = host_path(a); return raw(__NR_swapoff, (long)p.c_str()); }
    case 51: { auto p = a ? host_path(a) : std::string(); return raw(__NR_acct, a ? (long)p.c_str() : 0); }

    // Memory.
    case 45: return sys_brk(a);
    case 192: return sys_mmap2(a, b, c, d, int32_t(e), f);
    case 91: return sys_munmap(a, b);
    case 125: return sys_mprotect(a, b, c);
    case 163: return sys_mremap(a, b, c, d, e);
    // Allocators rely on MADV_DONTNEED reading back as zeros (Y0).
    case 220: return raw(__NR_madvise, P(a), b, c);
    case 219: return raw(__NR_mincore, P(a), b, P(c));
    case 144: return raw(__NR_msync, P(a), b, c);
    case 150: return raw(__NR_mlock, P(a), b);
    case 151: return raw(__NR_munlock, P(a), b);
    case 152: return raw(__NR_mlockall, a);
    case 153: return raw(__NR_munlockall);
    case 390: return raw(__NR_mlock2, P(a), b, c);
    case 389: return raw(__NR_membarrier, a, b, c);
    case 0xf0002:  // cacheflush(start, end, flags)
        if (b > a) invalidate_all(a, b - a);
        return 0;
    case 0xf0005: t->tpidruro() = a; return 0;  // set_tls
    case 0xf0006: return t->tpidruro();        // get_tls
    case 0xf0001: {                          // breakpoint
        t->fault_sig = SIGTRAP;
        t->fault_code = 1;
        t->fault_addr = R[15];
        return 0;
    }

    // Processes and identity.
    case 20: return raw(__NR_getpid);
    case 64: return raw(__NR_getppid);
    case 224: return raw(__NR_gettid);
    case 132: return raw(__NR_getpgid, ia);
    case 65: return raw(__NR_getpgid, 0);
    case 57: return raw(__NR_setpgid, ia, int32_t(b));
    case 66: return raw(__NR_setsid);
    case 147: return raw(__NR_getsid, ia);
    case 24: return uid16(raw(__NR_getuid));
    case 47: return uid16(raw(__NR_getgid));
    case 49: return uid16(raw(__NR_geteuid));
    case 50: return uid16(raw(__NR_getegid));
    case 23: return raw(__NR_setuid, from16(a));
    case 46: return raw(__NR_setgid, from16(a));
    case 70: return raw(__NR_setreuid, from16(a), from16(b));
    case 71: return raw(__NR_setregid, from16(a), from16(b));
    case 138: return raw(__NR_setfsuid, from16(a));
    case 139: return raw(__NR_setfsgid, from16(a));
    case 164: return raw(__NR_setresuid, from16(a), from16(b), from16(c));
    case 170: return raw(__NR_setresgid, from16(a), from16(b), from16(c));
    case 165: case 171: {
        uid_t r[3];
        long res = raw(nr == 165 ? __NR_getresuid : __NR_getresgid, (long)&r[0], (long)&r[1], (long)&r[2]);
        if (res == 0) {
            wr<uint16_t>(a, uid16(r[0]));
            wr<uint16_t>(b, uid16(r[1]));
            wr<uint16_t>(c, uid16(r[2]));
        }
        return res;
    }
    case 80: {
        std::vector<gid_t> g(65536);
        long n = raw(__NR_getgroups, ia ? std::min<long>(ia, 65536) : 0, (long)g.data());
        if (n > 0 && ia) for (long i = 0; i < n; i++) wr<uint16_t>(b + 2 * i, uid16(g[i]));
        return n;
    }
    case 81: {
        std::vector<gid_t> g(a);
        for (uint32_t i = 0; i < a && i < 65536; i++) g[i] = from16(rd<uint16_t>(b + 2 * i));
        return raw(__NR_setgroups, a, (long)g.data());
    }
    case 199: return raw(__NR_getuid);
    case 200: return raw(__NR_getgid);
    case 201: return raw(__NR_geteuid);
    case 202: return raw(__NR_getegid);
    case 203: return raw(__NR_setreuid, int32_t(a), int32_t(b));
    case 204: return raw(__NR_setregid, int32_t(a), int32_t(b));
    case 205: return raw(__NR_getgroups, ia, P(b));
    case 206: return raw(__NR_setgroups, ia, P(b));
    case 208: return raw(__NR_setresuid, int32_t(a), int32_t(b), int32_t(c));
    case 209: return raw(__NR_getresuid, P(a), P(b), P(c));
    case 210: return raw(__NR_setresgid, int32_t(a), int32_t(b), int32_t(c));
    case 211: return raw(__NR_getresgid, P(a), P(b), P(c));
    case 213: return raw(__NR_setuid, int32_t(a));
    case 214: return raw(__NR_setgid, int32_t(a));
    case 215: return raw(__NR_setfsuid, int32_t(a));
    case 216: return raw(__NR_setfsgid, int32_t(a));
    case 184: return raw(__NR_capget, P(a), P(b));
    case 185: return raw(__NR_capset, P(a), P(b));
    case 136: {
        // 32-bit bionic sets PER_LINUX32 at startup and aborts when that
        // fails, as it does on kernels without 32-bit support (the F6):
        // the personality type (low byte) is the guest's own, the flags
        // are the host's. uname gives "armv8l" either way (case 122).
        long cur = raw(__NR_personality, 0xffffffff);
        if (cur < 0) return cur;
        uint32_t old = (static_cast<uint32_t>(cur) & ~0xffu) | guest_personality.load();
        if (a == 0xffffffff) return old;
        long r = raw(__NR_personality, a & ~0xffu);
        if (r < 0) return r;
        guest_personality.store(a & 0xff);
        return old;
    }
    case 26: return -EPERM;  // ptrace: not for translated processes yet
    case 114: {
        struct rusage ru;
        long r = safe(__NR_wait4, ia, P(b), c, d ? reinterpret_cast<long>(&ru) : 0);
        if (r > 0 && d) rusage_out(d, ru);
        return r;
    }
    case 280: {
        siginfo_t si;
        struct rusage ru;
        memset(&si, 0, sizeof si);
        long r = safe(__NR_waitid, ia, int32_t(b), c ? reinterpret_cast<long>(&si) : 0, d, e ? reinterpret_cast<long>(&ru) : 0);
        if (r == 0 && c) {
            SigInfo32 g;
            host_siginfo_to_guest(si, g);
            memcpy(g2h(c), g.b, 128);
        }
        if (r == 0 && e) rusage_out(e, ru);
        return r;
    }
    case 256: t->clear_tid = a; return raw(__NR_gettid);
    case 338: if (b != 12) return -EINVAL; t->robust_list = a; return 0;
    case 339:
        if (a && int32_t(a) != t->tid) return -EPERM;
        wr<uint32_t>(b, t->robust_list);
        wr<uint32_t>(c, 12);
        return 0;
    case 172:  // prctl
        switch (a) {
        case PR_SET_SECCOMP:
            if (b == SECCOMP_MODE_FILTER) return install_guest_filter(c);
            return raw(__NR_prctl, a, b);
        case PR_GET_PDEATHSIG: return raw(__NR_prctl, a, P(b));
        case PR_SET_NAME: case PR_GET_NAME: return raw(__NR_prctl, a, P(b));
        case 0x53564d41:  // PR_SET_VMA: (PR_SET_VMA_ANON_NAME, addr, len, name)
            return raw(__NR_prctl, a, b, P(c), d, P(e));
        default: return raw(__NR_prctl, a, b, c, d, e);
        }
    case 383:  // seccomp(op, flags, args)
        if (a == SECCOMP_SET_MODE_FILTER) return install_guest_filter(c);
        if (a == SECCOMP_GET_ACTION_AVAIL) return raw(__NR_seccomp, a, b, P(c));
        return -EINVAL;
    case 34: {  // nice
        long cur = raw(__NR_getpriority, PRIO_PROCESS, 0);
        if (cur < 0) return cur;
        return raw(__NR_setpriority, PRIO_PROCESS, 0, 20 - cur + ia);
    }
    case 96: return raw(__NR_getpriority, ia, int32_t(b));
    case 97: return raw(__NR_setpriority, ia, int32_t(b), int32_t(c));
    case 314: return raw(__NR_ioprio_set, ia, int32_t(b), int32_t(c));
    case 315: return raw(__NR_ioprio_get, ia, int32_t(b));
    case 154: return raw(__NR_sched_setparam, ia, P(b));
    case 155: return raw(__NR_sched_getparam, ia, P(b));
    case 156: return raw(__NR_sched_setscheduler, ia, int32_t(b), P(c));
    case 157: return raw(__NR_sched_getscheduler, ia);
    case 158: return raw(__NR_sched_yield);
    case 159: return raw(__NR_sched_get_priority_max, ia);
    case 160: return raw(__NR_sched_get_priority_min, ia);
    case 161: {
        struct timespec ts;
        long r = raw(__NR_sched_rr_get_interval, ia, (long)&ts);
        if (r == 0) ts_out(b, ts);
        return r;
    }
    case 241: return raw(__NR_sched_setaffinity, ia, b, P(c));
    case 242: return raw(__NR_sched_getaffinity, ia, b, P(c));
    case 380: return raw(__NR_sched_setattr, ia, P(b), c);
    case 381: return raw(__NR_sched_getattr, ia, P(b), c, d);
    case 345: return raw(__NR_getcpu, P(a), P(b), 0);
    case 337: return raw(__NR_unshare, a);
    case 375: return raw(__NR_setns, ia, b);
    case 378: return raw(__NR_kcmp, ia, int32_t(b), c, d, e);
    case 74: return raw(__NR_sethostname, P(a), b);
    case 121: return raw(__NR_setdomainname, P(a), b);
    case 88: return raw(__NR_reboot, a, b, c, P(d));
    case 103: return raw(__NR_syslog, ia, P(b), c);
    case 122: {
        long r = raw(__NR_uname, P(a));
        if (r == 0) strcpy(static_cast<char*>(g2h(a)) + 65 * 4, "armv8l");
        return r;
    }
    case 116: {
        struct sysinfo s;
        long r = raw(__NR_sysinfo, (long)&s);
        if (r) return r;
        uint8_t o[64] = {};
        // Scale the sizes so that they fit 32 bits (mem_unit grows).
        uint64_t unit = s.mem_unit ? s.mem_unit : 1;
        while ((s.totalram + s.totalswap) / (unit / (s.mem_unit ? s.mem_unit : 1)) > 0xffffffffULL) unit <<= 1;
        uint64_t div = unit / (s.mem_unit ? s.mem_unit : 1);
        uint32_t w[] = {uint32_t(s.uptime), uint32_t(s.loads[0]), uint32_t(s.loads[1]), uint32_t(s.loads[2]),
                        uint32_t(s.totalram / div), uint32_t(s.freeram / div), uint32_t(s.sharedram / div),
                        uint32_t(s.bufferram / div), uint32_t(s.totalswap / div), uint32_t(s.freeswap / div)};
        memcpy(o, w, sizeof w);
        uint16_t procs = s.procs;
        memcpy(o + 40, &procs, 2);
        uint32_t hi[] = {uint32_t(s.totalhigh / div), uint32_t(s.freehigh / div), uint32_t(unit)};
        memcpy(o + 44, hi, sizeof hi);
        memcpy(g2h(a), o, 64);
        return 0;
    }
    case 191: case 76: {
        struct rlimit l;
        long r = ia == RLIMIT_AS ? get_guest_as(&l) : raw(__NR_getrlimit, ia, (long)&l);
        if (r) return r;
        wr<uint32_t>(b, l.rlim_cur > 0xFFFFFFFFu ? 0xFFFFFFFFu : l.rlim_cur);
        wr<uint32_t>(b + 4, l.rlim_max > 0xFFFFFFFFu ? 0xFFFFFFFFu : l.rlim_max);
        return 0;
    }
    case 75: {
        struct rlimit l;
        uint32_t cur = rd<uint32_t>(b), max = rd<uint32_t>(b + 4);
        l.rlim_cur = cur == 0xFFFFFFFFu ? RLIM_INFINITY : cur;
        l.rlim_max = max == 0xFFFFFFFFu ? RLIM_INFINITY : max;
        if (ia == RLIMIT_AS) return set_guest_as(l);
        return raw(__NR_setrlimit, ia, (long)&l);
    }
    case 369: {
        // prlimit64 on this process: RLIMIT_AS stays the guest's.
        if (int32_t(b) == RLIMIT_AS && (ia == 0 || ia == raw(__NR_getpid))) {
            struct rlimit old;
            get_guest_as(&old);
            if (c) {
                struct rlimit l;
                memcpy(&l, g2h(c), sizeof l);
                if (long r = set_guest_as(l)) return r;
            }
            if (d) memcpy(g2h(d), &old, sizeof old);
            return 0;
        }
        return raw(__NR_prlimit64, ia, b, P(c), P(d));
    }
    case 77: {
        struct rusage ru;
        long r = raw(__NR_getrusage, ia, (long)&ru);
        if (r == 0) rusage_out(b, ru);
        return r;
    }
    case 43: {
        struct tms tm;
        long r = raw(__NR_times, a ? (long)&tm : 0);
        if (a) {
            wr<int32_t>(a, tm.tms_utime);
            wr<int32_t>(a + 4, tm.tms_stime);
            wr<int32_t>(a + 8, tm.tms_cutime);
            wr<int32_t>(a + 12, tm.tms_cstime);
        }
        return static_cast<int32_t>(r);
    }

    // Time.
    case 263: case 264: {
        // clock_gettime through the host's vDSO (bionic's), without a
        // kernel entry: the guest has none of its own (card Y9).
        struct timespec ts;
        if (b && !space.allows(b, 8, PROT_WRITE)) return -EFAULT;
        long r = nr == 263 ? host_clock_gettime(ia, &ts) : raw(__NR_clock_getres, ia, (long)&ts);
        if (r == 0 && b) ts_out(b, ts);
        return r;
    }
    case 262: { struct timespec ts = ts_in(b); return raw(__NR_clock_settime, ia, (long)&ts); }
    case 403: {  // *_time64: the arm64 layout
        struct timespec ts;
        if (!space.allows(b, sizeof ts, PROT_WRITE)) return -EFAULT;
        if (int e = host_clock_gettime(ia, &ts)) return e;
        memcpy(g2h(b), &ts, sizeof ts);
        return 0;
    }
    case 404: return raw(__NR_clock_settime, ia, P(b));
    case 406: return raw(__NR_clock_getres, ia, P(b));
    case 407: return safe(__NR_clock_nanosleep, ia, b, P(c), P(d));
    case 412: { auto p = c ? host_path(b) : std::string(); return raw(__NR_utimensat, ia, b ? (long)p.c_str() : 0, P(c), d); }
    case 78: {
        struct timeval tv;
        if (a && !space.allows(a, 8, PROT_WRITE)) return -EFAULT;
        long r = b ? raw(__NR_gettimeofday, (long)&tv, P(b)) : (gettimeofday(&tv, nullptr) == 0 ? 0 : -errno);
        if (r == 0 && a) tv_out(a, tv);
        return r;
    }
    case 79: {
        struct timeval tv;
        if (a) tv = tv_in(a);
        return raw(__NR_settimeofday, a ? (long)&tv : 0, P(b));
    }
    case 13: {  // time
        struct timespec ts;
        raw(__NR_clock_gettime, CLOCK_REALTIME, (long)&ts);
        if (a) wr<int32_t>(a, ts.tv_sec);
        return static_cast<int32_t>(ts.tv_sec);
    }
    case 162: {
        struct timespec req = ts_in(a), rem{};
        long r = safe(__NR_nanosleep, (long)&req, (long)&rem);
        if (r == -EINTR && b) ts_out(b, rem);
        return r;
    }
    case 265: {
        struct timespec req = ts_in(c), rem{};
        long r = safe(__NR_clock_nanosleep, ia, b, (long)&req, (long)&rem);
        if (r == -EINTR && d) ts_out(d, rem);
        return r;
    }
    case 104: case 105: {  // setitimer, getitimer: itimerval
        struct itimerval n, o;
        if (nr == 104 && b) {
            n.it_interval = tv_in(b);
            n.it_value = tv_in(b + 8);
        }
        long r = nr == 104 ? raw(__NR_setitimer, ia, b ? (long)&n : 0, c ? (long)&o : 0) : raw(__NR_getitimer, ia, (long)&o);
        uint32_t out = nr == 104 ? c : b;
        if (r == 0 && out) {
            tv_out(out, o.it_interval);
            tv_out(out + 8, o.it_value);
        }
        return r;
    }
    case 257: return sigevent_timer_create(ia, b, c);
    case 258: return itimerspec_call(__NR_timer_settime, ia, b, c, d);
    case 259: return gettime_g(__NR_timer_gettime, ia, b);
    case 260: return raw(__NR_timer_getoverrun, ia);
    case 261: return raw(__NR_timer_delete, ia);
    case 350: return raw(__NR_timerfd_create, ia, b);
    case 353: return itimerspec_call(__NR_timerfd_settime, ia, b, c, d);
    case 354: return gettime_g(__NR_timerfd_gettime, ia, b);
    case 124: case 372: return -EPERM;  // adjtimex, clock_adjtime

    // Waiting and events.
    case 240: case 422: {  // futex, futex_time64
        int op = b & FUTEX_CMD_MASK;
        bool has_timeout = op == FUTEX_WAIT || op == FUTEX_WAIT_BITSET || op == FUTEX_LOCK_PI ||
                           op == FUTEX_WAIT_REQUEUE_PI || op == 13 /* FUTEX_LOCK_PI2 */;
        struct timespec ts;
        long arg4 = d;
        if (has_timeout && d) {
            if (nr == 240) {
                ts = ts_in(d);
                arg4 = (long)&ts;
            } else {
                arg4 = P(d);
            }
        }
        bool has_uaddr2 = op == FUTEX_REQUEUE || op == FUTEX_CMP_REQUEUE || op == FUTEX_WAKE_OP ||
                          op == FUTEX_CMP_REQUEUE_PI || op == FUTEX_WAIT_REQUEUE_PI;
        return safe(__NR_futex, P(a), b, c, arg4, has_uaddr2 ? P(e) : e, f);
    }
    case 168: return safe(__NR_ppoll, P(a), b, int32_t(c) < 0 ? 0 : [&] {
        static thread_local struct timespec ts;
        ts = {int32_t(c) / 1000, (int32_t(c) % 1000) * 1000000L};
        return (long)&ts;
    }(), 0, 8);
    case 336: { TsArg ts(c); return safe(__NR_ppoll, P(a), b, ts.ptr, P(d), e); }
    case 414: return safe(__NR_ppoll, P(a), b, P(c), P(d), e);
    case 142: {  // _newselect: the remaining time is written back
        struct timespec ts, *tp = nullptr;
        if (e) {
            struct timeval tv = tv_in(e);
            ts = {tv.tv_sec, tv.tv_usec * 1000};
            tp = &ts;
        }
        long r = safe(__NR_pselect6, ia, P(b), P(c), P(d), (long)tp, 0);
        if (e && r >= 0) tv_out(e, {ts.tv_sec, ts.tv_nsec / 1000});
        return r;
    }
    case 335: case 413: {  // pselect6: the sixth argument is { sigset*, size }
        struct timespec ts, *tp = nullptr;
        if (e) {
            if (nr == 335) {
                ts = ts_in(e);
                tp = &ts;
            } else {
                tp = reinterpret_cast<struct timespec*>(P(e));
            }
        }
        struct { long set; long size; } sm{}, *smp = nullptr;
        if (f) {
            sm.set = P(rd<uint32_t>(f));
            sm.size = rd<uint32_t>(f + 4);
            smp = &sm;
        }
        long r = safe(__NR_pselect6, ia, P(b), P(c), P(d), (long)tp, (long)smp);
        if (nr == 335 && e && r >= 0) ts_out(e, ts);
        return r;
    }
    case 250: return int32_t(a) <= 0 ? -EINVAL : raw(__NR_epoll_create1, 0);
    case 357: return raw(__NR_epoll_create1, a);
    case 251: return raw(__NR_epoll_ctl, ia, b, int32_t(c), P(d));  // epoll_event: same layout on arm and arm64
    case 252: return safe(__NR_epoll_pwait, ia, P(b), c, int32_t(d), 0, 8);
    case 346: return safe(__NR_epoll_pwait, ia, P(b), c, int32_t(d), P(e), f);
    case 351: return raw(__NR_eventfd2, a, 0);
    case 356: return raw(__NR_eventfd2, a, b);
    case 349: return raw(__NR_signalfd4, ia, P(b), c, 0);
    case 355: return raw(__NR_signalfd4, ia, P(b), c, d);

    // Signals.
    case 67: return sys_sigaction_old(ia, b, c);
    case 174: return sys_rt_sigaction(ia, b, c, d);
    case 126: return sys_sigprocmask_old(ia, b, c);
    case 175: return sys_rt_sigprocmask(ia, b, c, d);
    case 186: return sys_sigaltstack(a, b);
    case 72: {  // sigsuspend(restart, unused, mask): the old 32-bit mask
        uint64_t m = (t->mask & ~0xffffffffULL) | c;
        uint32_t tmp = R[13] - 16;  // below the stack pointer, unused by the guest now
        wr<uint64_t>(tmp, m);
        R[0] = static_cast<uint32_t>(-EINTR);
        sys_rt_sigsuspend(tmp, 8);
        return KEEP;
    }
    case 179:
        R[0] = static_cast<uint32_t>(-EINTR);
        sys_rt_sigsuspend(a, b);
        return KEEP;
    case 29: {  // pause
        for (;;) {
            long r = safe(__NR_ppoll, 0, 0, 0, 0, 8);
            if (r == -EINTR && !interrupted_for_nothing()) return -EINTR;
        }
    }
    case 73: {
        uint64_t m = 0;
        long r = sys_rt_sigpending(R[13] - 16, 8);
        if (r == 0) m = rd<uint64_t>(R[13] - 16);
        wr<uint32_t>(a, static_cast<uint32_t>(m));
        return r;
    }
    case 176: return sys_rt_sigpending(a, b);
    case 177: return sys_rt_sigtimedwait(a, b, c, d);
    case 119: sys_sigreturn(); return KEEP;
    case 173: sys_rt_sigreturn(); return KEEP;
    case 37: return raw(__NR_kill, ia, b);
    case 238: return raw(__NR_tkill, ia, b);
    case 268: return raw(__NR_tgkill, ia, int32_t(b), c);
    case 178: case 363: {
        SigInfo32 g;
        siginfo_t h;
        memcpy(g.b, g2h(nr == 178 ? c : d), 128);
        guest_siginfo_to_host(g, h);
        return nr == 178 ? raw(__NR_rt_sigqueueinfo, ia, b, (long)&h) : raw(__NR_rt_tgsigqueueinfo, ia, int32_t(b), c, (long)&h);
    }
    case 424: return raw(424 /* pidfd_send_signal */, ia, b, 0, d);
    case 434: return raw(434 /* pidfd_open */, ia, b);

    // Sockets.
    case 281: return raw(__NR_socket, a, b, c);
    case 282: return raw(__NR_bind, ia, P(b), c);
    case 283: return safe(__NR_connect, ia, P(b), c);
    case 284: return raw(__NR_listen, ia, b);
    case 285: return safe(__NR_accept, ia, P(b), P(c));
    case 366: return safe(__NR_accept4, ia, P(b), P(c), d);
    case 286: return raw(__NR_getsockname, ia, P(b), P(c));
    case 287: return raw(__NR_getpeername, ia, P(b), P(c));
    case 288: return raw(__NR_socketpair, a, b, c, P(d));
    case 289: return safe(__NR_sendto, ia, P(b), c, d, 0, 0);
    case 290: return safe(__NR_sendto, ia, P(b), c, d, P(e), f);
    case 291: return safe(__NR_recvfrom, ia, P(b), c, d, 0, 0);
    case 292: return safe(__NR_recvfrom, ia, P(b), c, d, P(e), P(f));
    case 293: return raw(__NR_shutdown, ia, b);
    case 294: return sockopt_g(true, ia, b, c, d, e);
    case 295: return sockopt_g(false, ia, b, c, d, e);
    case 296: {
        Msg m(b, true);
        return m.ok ? safe(__NR_sendmsg, ia, (long)&m.h, c) : -EINVAL;
    }
    case 297: {
        Msg m(b, false);
        if (!m.ok) return -EINVAL;
        long r = safe(__NR_recvmsg, ia, (long)&m.h, c);
        if (r >= 0) m.finish_recv();
        return r;
    }
    case 374: case 365: {  // sendmmsg, recvmmsg: arrays of { msghdr, len }
        uint32_t n = std::min<uint32_t>(c, 1024);
        std::vector<std::unique_ptr<Msg>> ms;
        std::vector<struct mmsghdr> hv(n);
        for (uint32_t i = 0; i < n; i++) {
            ms.push_back(std::make_unique<Msg>(b + 32 * i, nr == 374));
            if (!ms.back()->ok) return -EINVAL;
            hv[i].msg_hdr = ms.back()->h;
        }
        long r;
        if (nr == 374) {
            r = safe(__NR_sendmmsg, ia, (long)hv.data(), n, d);
        } else {
            TsArg ts(e);
            r = safe(__NR_recvmmsg, ia, (long)hv.data(), n, d, ts.ptr);
        }
        for (long i = 0; i < r; i++) {
            if (nr == 365) {
                ms[i]->h = hv[i].msg_hdr;
                ms[i]->finish_recv();
            }
            wr<uint32_t>(b + 32 * i + 28, hv[i].msg_len);
        }
        return r;
    }

    default:
        if (trace || nr < 0xf0000)
            logf("unhandled syscall %u (%#x, %#x, %#x) at pc %#x\n", nr, a, b, c, R[15]);
        return -ENOSYS;
    }
}

std::string guest_exe;

// Restartable after a handler with SA_RESTART (signal(7)); the rest end
// with EINTR whatever the flag says.
static bool restartable(uint32_t nr) {
    switch (nr) {
    case 168: case 336: case 142: case 335: case 252: case 346: case 162: case 265: case 29: case 72: case 179:
    case 177: case 414: case 413: case 407:
        return false;
    default:
        return true;
    }
}

bool next_signal_restarts();

void do_syscall(Thread* t) {
    auto& R = t->jit->Regs();
    uint32_t nr = R[7];
    uint32_t pc = R[15];
    int data = 0;
    sync_cmdline();
    switch (filter_check(nr, pc, R, &data)) {
    case Verdict::Allow: break;
    case Verdict::Errno: R[0] = static_cast<uint32_t>(-data); return;
    case Verdict::Kill:
        logf("seccomp: syscall %u killed the process\n", nr);
        raw(__NR_exit_group, 128 + SIGSYS);
        break;
    case Verdict::Trap: {
        // As the kernel's seccomp_send_sigsys(): the call is not made.
        SigInfo32 info{};
        int32_t w[] = {SIGSYS, data, 1 /* SYS_SECCOMP */, static_cast<int32_t>(pc), static_cast<int32_t>(nr),
                       static_cast<int32_t>(0x40000028) /* AUDIT_ARCH_ARM */};
        memcpy(info.b, w, sizeof w);
        if (trace && (!trace_some || (nr < 512 && trace_only[nr])))
            logf("[%d] %u(%#x, %#x, %#x) trapped  pc %#x\n", t->tid, nr, R[0], R[1], R[2], pc);
        deliver_now(info);
        return;
    }
    }
    auto saved = R;
    long r;
    // Card Y10: a call writing into a code page fails with EFAULT and is
    // made again (below), when the page was the first it wrote. A read
    // stops at one further in and returns short, with no error, and a
    // datagram socket drops its message on the failure: these calls' buffers
    // are kept writable for the whole call (KernelWrite).
    KernelWrite kw;
    switch (nr) {
    case 3: case 180: case 291: case 292:  // read, pread64, recv, recvfrom
        kw.add(R[1], R[2]);
        break;
    case 145: case 361: {  // readv, preadv
        uint32_t cnt = R[2] < 8 ? R[2] : 8;
        if (space.allows(R[1], cnt * 8, PROT_READ))
            for (uint32_t i = 0; i < cnt; i++) kw.add(rd<uint32_t>(R[1] + i * 8), rd<uint32_t>(R[1] + i * 8 + 4));
        break;
    }
    case 297:  // recvmsg: msg_name, msg_iov, msg_control
        if (space.allows(R[1], 28, PROT_READ)) {
            uint32_t m = R[1], iov = rd<uint32_t>(m + 8), cnt = rd<uint32_t>(m + 12);
            kw.add(rd<uint32_t>(m), rd<uint32_t>(m + 4));
            kw.add(rd<uint32_t>(m + 16), rd<uint32_t>(m + 20));
            if (cnt > 6) cnt = 6;
            if (space.allows(iov, cnt * 8, PROT_READ))
                for (uint32_t i = 0; i < cnt; i++) kw.add(rd<uint32_t>(iov + i * 8), rd<uint32_t>(iov + i * 8 + 4));
        }
        break;
    }
    // Traced calls carry their start (ms on CLOCK_MONOTONIC) and duration.
    bool traced = trace && (!trace_some || (nr < 512 && trace_only[nr]));
    timespec t0{};
    if (traced) clock_gettime(CLOCK_MONOTONIC, &t0);
    for (;;) {
        r = syscall32(t, nr, R);
        // The kernel wrote into a write-protected code page (card Y10):
        // release them all and make the call again (it had no effect).
        if (r == -EFAULT && space.n_code_pages.load(std::memory_order_relaxed) && release_code_pages()) {
            R = saved;
            continue;
        }
        if (r != -EINTR || !interrupted_for_nothing()) break;
        R = saved;  // nothing for the guest: make the call again
    }
    if (traced) {
        timespec t1{};
        clock_gettime(CLOCK_MONOTONIC, &t1);
        long us = (t1.tv_sec - t0.tv_sec) * 1000000 + (t1.tv_nsec - t0.tv_nsec) / 1000;
        if (us >= trace_min_us)
            logf("%ld.%03ld [%d] %u(%#x, %#x, %#x) = %ld  %ld us  pc %#x lr %#x\n", static_cast<long>(t0.tv_sec),
             t0.tv_nsec / 1000000, t->tid, nr, saved[0], saved[1], saved[2], r == KEEP ? 0L : r, us, pc, saved[14]);
    }
    // The arm32 loader maps the process state with mmap2: look for the
    // container's log then (not on every call: it takes the space lock).
    if (!log_ready && nr == 192 && r >= 0) log_ready = log_init();
    if (r == KEEP) return;
    if (r == -EINTR && restartable(nr) && next_signal_restarts()) {
        R = saved;
        R[15] = pc - ((t->jit->Cpsr() & 0x20) ? 2 : 4);
        return;
    }
    R[0] = static_cast<uint32_t>(r);
}

}  // namespace a32
