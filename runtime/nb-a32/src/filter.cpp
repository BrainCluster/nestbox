// The guest's seccomp filter (spec section 3.1): the arm32 loader installs
// the shim's program, which covers both architectures. nb-a32 gives it to
// the kernel (its arm64 rules then apply to native programs and to nb-a32,
// whose zone they allow) and runs it itself, as the kernel would, on every
// guest SVC.
#include "a32.h"

#include <errno.h>
#include <linux/audit.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <unistd.h>

namespace a32 {

Filter guest_filter;

namespace {

struct Insn {
    uint16_t code;
    uint8_t jt, jf;
    uint32_t k;
};

// `*used_args` is set when the program read the syscall's arguments (or the
// data's length): its verdict may then differ for the same number and pc.
uint32_t run_bpf(const std::vector<uint64_t>& prog, const uint8_t* data, size_t len, bool* used_args) {
    uint32_t A = 0, X = 0, M[16] = {};
    size_t pc = 0;
    while (pc < prog.size()) {
        Insn i;
        memcpy(&i, &prog[pc++], sizeof i);
        uint32_t src = BPF_SRC(i.code) == BPF_X ? X : i.k;
        switch (BPF_CLASS(i.code)) {
        case BPF_LD:
            if (BPF_MODE(i.code) == BPF_ABS && BPF_SIZE(i.code) == BPF_W && i.k + 4 <= len) {
                memcpy(&A, data + i.k, 4);
                if (i.k >= offsetof(struct seccomp_data, args)) *used_args = true;
            } else if (BPF_MODE(i.code) == BPF_IMM) A = i.k;
            else if (BPF_MODE(i.code) == BPF_MEM) A = M[i.k & 15];
            else if (BPF_MODE(i.code) == BPF_LEN) A = len, *used_args = true;
            else return SECCOMP_RET_KILL_PROCESS;
            break;
        case BPF_LDX:
            if (BPF_MODE(i.code) == BPF_IMM) X = i.k;
            else if (BPF_MODE(i.code) == BPF_MEM) X = M[i.k & 15];
            else if (BPF_MODE(i.code) == BPF_LEN) X = len, *used_args = true;
            else return SECCOMP_RET_KILL_PROCESS;
            break;
        case BPF_ST: M[i.k & 15] = A; break;
        case BPF_STX: M[i.k & 15] = X; break;
        case BPF_ALU:
            switch (BPF_OP(i.code)) {
            case BPF_ADD: A += src; break;
            case BPF_SUB: A -= src; break;
            case BPF_MUL: A *= src; break;
            case BPF_DIV: if (!src) return SECCOMP_RET_KILL_PROCESS; A /= src; break;
            case BPF_MOD: if (!src) return SECCOMP_RET_KILL_PROCESS; A %= src; break;
            case BPF_AND: A &= src; break;
            case BPF_OR: A |= src; break;
            case BPF_XOR: A ^= src; break;
            case BPF_LSH: A <<= src; break;
            case BPF_RSH: A >>= src; break;
            case BPF_NEG: A = -A; break;
            default: return SECCOMP_RET_KILL_PROCESS;
            }
            break;
        case BPF_JMP: {
            bool t;
            switch (BPF_OP(i.code)) {
            case BPF_JA: pc += i.k; continue;
            case BPF_JEQ: t = A == src; break;
            case BPF_JGT: t = A > src; break;
            case BPF_JGE: t = A >= src; break;
            case BPF_JSET: t = (A & src) != 0; break;
            default: return SECCOMP_RET_KILL_PROCESS;
            }
            pc += t ? i.jt : i.jf;
            break;
        }
        case BPF_RET: return BPF_RVAL(i.code) == BPF_A ? A : i.k;
        case BPF_MISC:
            if (BPF_MISCOP(i.code) == BPF_TAX) X = A;
            else A = X;
            break;
        }
    }
    return SECCOMP_RET_KILL_PROCESS;
}

}  // namespace

// Card Y9: the program ran on every guest syscall (about a seventh of a
// translated binder transaction). A verdict that did not depend on the
// arguments is the same for the same number from the same pc (bionic's
// syscall stubs), so each thread keeps those: one 64-bit word per entry,
// direct-mapped, packing a valid bit, the number, the pc and the verdict.
// A new program (a new generation) empties every thread's table.
std::atomic<uint32_t> filter_generation{1};

namespace {

constexpr size_t CACHE = 1024;
struct VerdictCache {
    uint32_t generation = 0;
    std::array<uint64_t, CACHE> e{};
};
thread_local VerdictCache vcache;

uint64_t cache_key(uint32_t nr, uint32_t pc) { return (uint64_t(1) << 63) | (uint64_t(nr & 0x3ff) << 32) | pc; }

}  // namespace

Verdict filter_check(uint32_t nr, uint32_t pc, const std::array<uint32_t, 16>& R, int* data) {
    if (guest_filter.prog.empty()) return Verdict::Allow;
    uint32_t gen = filter_generation.load(std::memory_order_relaxed);
    if (vcache.generation != gen) {
        vcache.e.fill(0);
        vcache.generation = gen;
    }
    // Entry: a key (valid bit, number, pc), then the verdict and its data.
    size_t slot = ((pc >> 1) ^ (nr * 0x9e37u)) & (CACHE / 2 - 1);
    uint64_t key = cache_key(nr, pc);
    if (nr < 0x400 && vcache.e[2 * slot] == key) {
        uint64_t v = vcache.e[2 * slot + 1];
        *data = static_cast<int>(v & 0xffff);
        return static_cast<Verdict>(v >> 16);
    }
    struct seccomp_data d{};
    d.nr = static_cast<int>(nr);
    d.arch = AUDIT_ARCH_ARM;
    d.instruction_pointer = pc;
    for (int i = 0; i < 6; i++) d.args[i] = R[i];
    bool used_args = false;
    uint32_t r = run_bpf(guest_filter.prog, reinterpret_cast<const uint8_t*>(&d), sizeof d, &used_args);
    *data = r & SECCOMP_RET_DATA;
    Verdict v;
    switch (r & SECCOMP_RET_ACTION_FULL) {
    case SECCOMP_RET_ALLOW:
    case SECCOMP_RET_LOG: v = Verdict::Allow; break;
    case SECCOMP_RET_TRAP: v = Verdict::Trap; break;
    case SECCOMP_RET_ERRNO: v = Verdict::Errno; break;
    default: v = Verdict::Kill; break;
    }
    if (!used_args && nr < 0x400 && v != Verdict::Kill) {
        vcache.e[2 * slot] = key;
        vcache.e[2 * slot + 1] = (uint64_t(v) << 16) | (*data & 0xffff);
    }
    return v;
}

// prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, fprog) and seccomp(): the
// guest's struct sock_fprog is { u16 len; u32 filter }.
long install_guest_filter(uint32_t fprog) {
    uint16_t len = rd<uint16_t>(fprog);
    uint32_t insns = rd<uint32_t>(fprog + 4);
    if (!len || len > BPF_MAXINSNS) return -EINVAL;
    std::vector<uint64_t> prog(len);
    memcpy(prog.data(), g2h(insns), len * 8u);
    struct sock_fprog host{len, reinterpret_cast<sock_filter*>(prog.data())};
    long r = raw(__NR_prctl, PR_SET_SECCOMP, SECCOMP_MODE_FILTER, reinterpret_cast<long>(&host));
    if (r) return r;
    // A second filter adds to the first in the kernel; the guest's view
    // keeps the newest, which is all the shim ever installs.
    guest_filter.prog = std::move(prog);
    filter_generation.fetch_add(1);
    return 0;
}

// Across execve the next nb-a32 gets the program in a memfd (the arm32
// loader does not install it again: the state says it is installed).
int filter_fd_for_exec() {
    if (guest_filter.prog.empty()) return -1;
    int fd = static_cast<int>(raw(__NR_memfd_create, reinterpret_cast<long>("nb-a32-filter"), 0));
    if (fd < 0) return -1;
    raw(__NR_write, fd, reinterpret_cast<long>(guest_filter.prog.data()), guest_filter.prog.size() * 8);
    return fd;
}

void filter_load_fd(int fd) {
    off_t n = lseek(fd, 0, SEEK_END);
    if (n > 0 && n % 8 == 0) {
        guest_filter.prog.resize(n / 8);
        pread(fd, guest_filter.prog.data(), n, 0);
        filter_generation.fetch_add(1);
    }
    close(fd);
}

}  // namespace a32
