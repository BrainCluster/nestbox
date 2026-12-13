// nb-a32 (docs/specs/arm32-translation.md): runs a 32-bit ARM Linux
// process inside this 64-bit one. Guest memory is a 4 GiB arena whose
// offsets are guest addresses; Dynarmic translates the guest's A32/T32 code;
// syscalls.cpp stands in for the kernel's arm32 compat layer.
//
// Usage: nb-a32 [options] PROGRAM [ARGS...]
//
// In a container, the shim runs it as `nb-a32 libnb_loader_32.so <fd>:<exe>
// ARGS...` (SP1's exec convention with nb-a32 in front): the arm32 loader
// and shim then run translated, unchanged.
//
//   --filter FD   the guest's seccomp program, from the nb-a32 that exec'd
//                 this one (spec section 3.1)
//   --root DIR    tests: guest paths starting with / resolve under DIR
//   --root-owner  tests: files are reported as root's (the shim's job)
//   --exe PATH    tests: the guest path of PROGRAM (/proc/self/exe)
//   --seccomp     tests: allow syscalls from nb-a32's zone only
#include "a32.h"

#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/auxv.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <unistd.h>

namespace a32 {

bool trace = false;
std::string self_exe, root;
bool root_owner = false;
extern std::string guest_exe;

namespace {

// In a container, `<container>/log/a32.log`: the guest's stderr is usually
// /dev/null (init points it there). The container comes from the process
// state the arm32 loader maps in the shim's zone (nb_abi::ProcState: magic,
// version, used_len, filter_installed, then `root`, a u16 length and 254
// bytes). Opened for each message, so that the guest never sees the fd.
std::string log_path;
std::string container_path;

}  // namespace

bool log_ready = false;
bool smc_protect = true;
bool stats_on = false;
bool trace_some = false;
long trace_min_us = 0;
std::bitset<512> trace_only;

namespace {

std::string find_log_path() {
    constexpr uint32_t STATE = SHIM_ZONE + 0x80'0000;
    if (!log_path.empty()) return log_path;
    if (!space.lock.try_lock()) return {};
    space.lock.unlock();
    if (!space.allows(STATE, 16 + 256, PROT_READ) || rd<uint32_t>(STATE) != 0x4E42'5354) return {};
    uint16_t len = rd<uint16_t>(STATE + 16);
    if (len == 0 || len > 254) return {};
    std::string r(static_cast<const char*>(g2h(STATE + 18)), len);
    auto slash = r.rfind('/');
    if (slash == std::string::npos) return {};
    log_path = r.substr(0, slash) + "/log/a32.log";
    container_path = r.substr(0, slash);
    // Card Y10: protection of writable code pages, unless the container
    // turns it off (pages protected until now are released as written).
    if (raw(__NR_faccessat, AT_FDCWD, reinterpret_cast<long>((r.substr(0, slash) + "/a32-no-smc").c_str()), F_OK) == 0)
        smc_protect = false;
    // Measuring: what each thread translates, logged on SIGURG and at
    // thread exit, while the container has an `a32-stats` file
    // (thread.cpp, stats_code_read).
    if (raw(__NR_faccessat, AT_FDCWD, reinterpret_cast<long>((r.substr(0, slash) + "/a32-stats").c_str()), F_OK) == 0)
        stats_on = true;
    // Debugging: guest syscalls into the log while the container has an
    // `a32-trace` file: every one, or those whose numbers it lists.
    long tfd = raw(__NR_openat, AT_FDCWD, reinterpret_cast<long>((r.substr(0, slash) + "/a32-trace").c_str()),
                   O_RDONLY | O_CLOEXEC);
    if (tfd >= 0) {
        char nums[512];
        long n = raw(__NR_read, tfd, reinterpret_cast<long>(nums), sizeof nums - 1);
        raw(__NR_close, tfd);
        nums[n > 0 ? n : 0] = 0;
        if (char* ms = strstr(nums, "ms=")) {
            trace_min_us = strtol(ms + 3, nullptr, 10) * 1000;
            memset(ms, ' ', 3);
            for (char* q = ms + 3; *q >= '0' && *q <= '9'; q++) *q = ' ';
        }
        for (char* p = nums; *p;) {
            char* end;
            long v = strtol(p, &end, 10);
            if (end == p) {
                p++;
                continue;
            }
            if (v >= 0 && v < 512) trace_only[v] = true, trace_some = true;
            p = end;
        }
        trace = true;
    }
    return log_path;
}

void emit(const char* text, int n) {
    char line[1200];
    int m = snprintf(line, sizeof line, "nb-a32[%ld]: %.*s", raw(__NR_getpid), n, text);
    if (m > static_cast<int>(sizeof line) - 1) m = sizeof line - 1;
    std::string p = find_log_path();
    if (!p.empty()) {
        long fd = raw(__NR_openat, AT_FDCWD, reinterpret_cast<long>(p.c_str()),
                      O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0600);
        if (fd >= 0) {
            raw(__NR_write, fd, reinterpret_cast<long>(line), m);
            raw(__NR_close, fd);
            return;
        }
    }
    raw(__NR_write, 2, reinterpret_cast<long>(line), m);
}

}  // namespace

bool log_init() { return !find_log_path().empty(); }

std::string container_dir() {
    find_log_path();
    return container_path;
}

// nb-a32's own copies of the guest's argument strings, at the end of its
// command line (main), and their length: 0 where they are not one block.
static char* host_args = nullptr;
static uint32_t host_args_len = 0;

void sync_cmdline() {
    uint32_t n = guest_args.len < host_args_len ? guest_args.len : host_args_len;
    if (n == 0) return;
    const char* g = static_cast<const char*>(g2h(guest_args.start));
    if (memcmp(g, host_args, n) != 0) memcpy(host_args, g, n);
}

void die(const char* fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    char buf[1024];
    int n = vsnprintf(buf, sizeof buf - 1, fmt, ap);
    va_end(ap);
    if (n > static_cast<int>(sizeof buf) - 2) n = sizeof buf - 2;
    buf[n++] = '\n';
    emit(buf, n);
    _exit(126);
}

void logf(const char* fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    char buf[1024];
    int n = vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    if (n > static_cast<int>(sizeof buf) - 1) n = sizeof buf - 1;
    emit(buf, n);
}

long raw(long n, long a, long b, long c, long d, long e, long f) {
    register long x8 asm("x8") = n;
    register long x0 asm("x0") = a;
    register long x1 asm("x1") = b;
    register long x2 asm("x2") = c;
    register long x3 asm("x3") = d;
    register long x4 asm("x4") = e;
    register long x5 asm("x5") = f;
    asm volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5) : "memory");
    return x0;
}

std::string host_path(uint32_t gaddr) {
    const char* p = static_cast<const char*>(g2h(gaddr));
    if (p[0] == '/' && !root.empty() && strncmp(p, "/proc", 5) != 0 && strncmp(p, "/dev/null", 9) != 0) return root + p;
    return p;
}

}  // namespace a32

using namespace a32;

// Signal returns. arm64 bionic leaves them to the vDSO's trampoline, whose
// rt_sigreturn a filter that allows nb-a32's zone only refuses (Y0). Every
// host handler gets this one in the zone instead (SA_RESTORER).
extern "C" void nb_a32_restorer();
asm(R"(
    .text
    .globl nb_a32_restorer
    .type nb_a32_restorer, %function
nb_a32_restorer:
    mov x8, #139
    svc #0
)");

namespace {

struct KernelSigaction {
    uint64_t handler, flags, restorer, mask;
};

void fix_restorers() {
    for (int sig = 1; sig <= 64; sig++) {
        KernelSigaction cur{};
        if (raw(__NR_rt_sigaction, sig, 0, reinterpret_cast<long>(&cur), 8) != 0) continue;
        if (cur.handler <= 1 || (cur.flags & 0x04000000)) continue;
        cur.flags |= 0x04000000;
        cur.restorer = reinterpret_cast<uint64_t>(&nb_a32_restorer);
        raw(__NR_rt_sigaction, sig, reinterpret_cast<long>(&cur), 0, 8);
    }
}

void install_zone_filter() {
    constexpr uint32_t ip = offsetof(struct seccomp_data, instruction_pointer);
    struct sock_filter f[] = {
        BPF_STMT(BPF_LD | BPF_W | BPF_ABS, ip + 4),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, uint32_t(ZONE >> 32), 0, 3),
        BPF_STMT(BPF_LD | BPF_W | BPF_ABS, ip),
        BPF_JUMP(BPF_JMP | BPF_JGE | BPF_K, uint32_t(ZONE_SIZE), 1, 0),
        BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
        BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS),
    };
    struct sock_fprog prog = {static_cast<unsigned short>(sizeof f / sizeof f[0]), f};
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) || prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog))
        die("seccomp: %s", strerror(errno));
}

}  // namespace

int main(int argc, char** argv, char** envp) {
    bool zone_filter = false;
    int i = 1;
    for (; i < argc && argv[i][0] == '-' && argv[i][1] == '-'; i++) {
        std::string o = argv[i];
        if (o == "--root" && i + 1 < argc) root = argv[++i];
        else if (o == "--root-owner") root_owner = true;
        else if (o == "--seccomp") zone_filter = true;
        else if (o == "--filter" && i + 1 < argc) filter_load_fd(atoi(argv[++i]));
        else if (o == "--exe" && i + 1 < argc) guest_exe = argv[++i];
        else die("unknown option %s", o.c_str());
    }
    if (i >= argc) die("usage: nb-a32 [options] PROGRAM [ARGS...]");
    while (!root.empty() && root.back() == '/') root.pop_back();
    trace = getenv("NB_A32_TRACE") != nullptr;
    if (const char* s = getenv("NB_A32_SMC")) smc_protect = strcmp(s, "0") != 0;  // card Y10, on by default
    char real[4096];
    self_exe = realpath("/proc/self/exe", real) ? real : argv[0];
    // The kernel's rule for the legacy layout; the guest's loader restores
    // the limit (nb_abi::PROFILE_LEGACY_MMAP).
    {
        struct rlimit l;
        space.bottom_up = getrlimit(RLIMIT_STACK, &l) == 0 && l.rlim_cur == RLIM_INFINITY;
    }

    if (mmap(g2h(0), ARENA_SIZE, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE | MAP_FIXED_NOREPLACE, -1, 0) !=
        g2h(0))
        die("cannot reserve the arena: %s", strerror(errno));
    install_host_handlers();
    if (zone_filter) install_zone_filter();

    std::vector<std::string> args(argv + i, argv + argc);
    {
        // The kernel's strings for these arguments: one block, in order.
        size_t len = 0;
        bool contiguous = true;
        for (int k = i; k < argc; k++) {
            if (argv[k] != argv[i] + len) contiguous = false;
            len += strlen(argv[k]) + 1;
        }
        if (contiguous) {
            host_args = argv[i];
            host_args_len = static_cast<uint32_t>(len);
        }
    }
    if (guest_exe.empty()) guest_exe = args[0];
    for (const auto& a : args)
        if (a == "--zygote") is_zygote = true;
    std::string exe_path = args[0][0] == '/' && !root.empty() ? root + args[0] : args[0];
    Image exe = load_elf(exe_path, false);
    {
        std::lock_guard g(space.lock);
        space.brk_start = space.brk_cur = exe.end;
    }
    Image interp;
    bool has_interp = !exe.interp.empty();
    if (has_interp) interp = load_elf(root + exe.interp, true);
    map_vectors();
    uint32_t sp = build_stack(exe, has_interp ? &interp : nullptr, args, envp, guest_exe);

    uint32_t entry = has_interp ? interp.entry : exe.entry;
    std::array<uint32_t, 16> regs{};
    regs[13] = sp;
    regs[15] = entry & ~1u;
    Thread* t = new_thread(regs, 0x10 | (entry & 1 ? 0x20 : 0), nullptr);
    t->tid = static_cast<int>(raw(__NR_gettid));
    self = t;
    fix_restorers();  // Dynarmic's fastmem fault handler exists now
    signals_init();
    if (trace)
        logf("exe %#x-%#x entry %#x, interp bias %#x entry %#x, sp %#x\n", exe.bias, exe.end, exe.entry, interp.bias,
             interp.entry, sp);
    run(t);
}

namespace a32 {

// The host kernel's vDSO clock (card Y9): nb-a32 is static, and its bionic
// makes a real syscall for clock_gettime. Found once by name in the vDSO's
// dynamic symbols; null if absent.
using VdsoClock = int (*)(clockid_t, struct timespec*);

static VdsoClock find_vdso_clock() {
    auto base = reinterpret_cast<const uint8_t*>(getauxval(AT_SYSINFO_EHDR));
    if (!base) return nullptr;
    auto eh = reinterpret_cast<const Elf64_Ehdr*>(base);
    auto ph = reinterpret_cast<const Elf64_Phdr*>(base + eh->e_phoff);
    uint64_t load_off = 0;
    const Elf64_Dyn* dyn = nullptr;
    for (int i = 0; i < eh->e_phnum; i++) {
        if (ph[i].p_type == PT_LOAD) load_off = ph[i].p_vaddr - ph[i].p_offset;
        if (ph[i].p_type == PT_DYNAMIC) dyn = reinterpret_cast<const Elf64_Dyn*>(base + ph[i].p_offset);
    }
    (void)dyn;
    // The dynamic symbols from the section headers: the vDSO may have no
    // DT_HASH (only DT_GNU_HASH), which would give their number.
    auto sh = reinterpret_cast<const Elf64_Shdr*>(base + eh->e_shoff);
    for (int i = 0; eh->e_shoff && i < eh->e_shnum; i++) {
        if (sh[i].sh_type != SHT_DYNSYM || !sh[i].sh_entsize) continue;
        auto syms = reinterpret_cast<const Elf64_Sym*>(base + sh[i].sh_offset);
        const char* strs = reinterpret_cast<const char*>(base + sh[sh[i].sh_link].sh_offset);
        for (uint64_t k = 0; k < sh[i].sh_size / sh[i].sh_entsize; k++)
            if (syms[k].st_shndx != SHN_UNDEF && !strcmp(strs + syms[k].st_name, "__kernel_clock_gettime"))
                return reinterpret_cast<VdsoClock>(
                    reinterpret_cast<uintptr_t>(base + (syms[k].st_value - load_off)));
    }
    return nullptr;
}

int host_clock_gettime(clockid_t id, struct timespec* ts) {
    static VdsoClock vdso = find_vdso_clock();
    if (vdso) {
        int r = vdso(id, ts);
        return r == 0 ? 0 : (r < 0 ? r : -r);
    }
    long r = raw(__NR_clock_gettime, id, reinterpret_cast<long>(ts));
    return static_cast<int>(r);
}

}  // namespace a32
