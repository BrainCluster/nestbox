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

#include <errno.h>
#include <fcntl.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <unistd.h>

namespace a32 {

bool trace = false;
std::string self_exe, root;
bool root_owner = false;
extern std::string guest_exe;

void die(const char* fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    char buf[512];
    int n = vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    fprintf(stderr, "nb-a32: %.*s\n", n, buf);
    _exit(126);
}

void logf(const char* fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    fputs("nb-a32: ", stderr);
    vfprintf(stderr, fmt, ap);
    va_end(ap);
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
    char real[4096];
    self_exe = realpath("/proc/self/exe", real) ? real : argv[0];

    if (mmap(g2h(0), ARENA_SIZE, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE | MAP_FIXED_NOREPLACE, -1, 0) !=
        g2h(0))
        die("cannot reserve the arena: %s", strerror(errno));
    install_host_handlers();
    if (zone_filter) install_zone_filter();

    std::vector<std::string> args(argv + i, argv + argc);
    if (guest_exe.empty()) guest_exe = args[0];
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
