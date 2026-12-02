// nb-a32, card Y0 spike (docs/specs/arm32-translation.md).
//
// Runs one 32-bit ARM Linux program (static, or dynamic through its
// PT_INTERP linker) inside this 64-bit process: guest memory is a 4 GiB
// arena whose offsets are guest addresses, Dynarmic translates the guest's
// A32/T32 code, and a small table of arm32 syscalls is made on the arm64
// kernel with the 32-bit structures converted. Single-threaded, no signals,
// no fork or exec: enough for a shell builtin, `ls` and a benchmark.
//
// Usage: nb-a32 [--root DIR] [--seccomp] [--stats] PROGRAM [ARGS...]
//   --root DIR  guest paths starting with / resolve under DIR (not /proc)
//   --seccomp   allow syscalls only from this program's zone (spec 3.7)
//   --stats     print syscall counts and the run time at exit
//   --root-owner  report every file as owned by root (as the shim's SP4
//               metadata would): 4.4's bionic needs it for its property area

#include <dynarmic/interface/A32/a32.h>
#include <dynarmic/interface/A32/config.h>
#include <dynarmic/interface/A32/coprocessor.h>
#include <dynarmic/interface/exclusive_monitor.h>

#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <signal.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <map>
#include <memory>
#include <string>
#include <vector>

namespace {

// ---------------------------------------------------------------------------
// Layout (spec sections 3.3 and 3.7).

constexpr uint64_t ARENA = 0x40'0000'0000ULL;
constexpr uint64_t ARENA_SIZE = 1ULL << 32;
constexpr uint32_t PAGE = 4096;
constexpr uint32_t STACK_TOP = 0xFFFE'0000;   // below the vectors page
constexpr uint32_t STACK_SIZE = 8u << 20;
constexpr uint32_t MMAP_TOP = STACK_TOP - STACK_SIZE - (16u << 20);
constexpr uint32_t MMAP_LOW = 0x1000'0000;
constexpr uint64_t ZONE = 0x30'0000'0000ULL;  // this program's link base
constexpr uint64_t ZONE_SIZE = 64ULL << 20;

inline void* g2h(uint32_t a) { return reinterpret_cast<void*>(ARENA + a); }
inline void* gp(uint32_t a) { return a ? g2h(a) : nullptr; }
inline uint32_t page_up(uint64_t v) { return static_cast<uint32_t>((v + PAGE - 1) & ~uint64_t(PAGE - 1)); }

[[noreturn]] void die(const char* fmt, ...) __attribute__((format(printf, 1, 2)));
void die(const char* fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    fputs("nb-a32: ", stderr);
    vfprintf(stderr, fmt, ap);
    fputc('\n', stderr);
    va_end(ap);
    _exit(126);
}

// A raw arm64 syscall: the result is -errno on failure, as the guest wants.
long raw(long n, long a = 0, long b = 0, long c = 0, long d = 0, long e = 0, long f = 0) {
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

// ---------------------------------------------------------------------------
// Guest address space: which arena ranges are mapped (spec section 3.3).

struct Space {
    std::map<uint32_t, uint32_t> regions;  // start -> end (exclusive)
    uint32_t brk_start = 0, brk_cur = 0;

    void remove(uint32_t start, uint32_t end) {
        auto it = regions.lower_bound(start);
        if (it != regions.begin()) --it;
        while (it != regions.end() && it->first < end) {
            uint32_t s = it->first, e = it->second;
            if (e <= start) { ++it; continue; }
            it = regions.erase(it);
            if (s < start) regions[s] = start;
            if (e > end) regions[end] = e;
        }
    }
    void add(uint32_t start, uint32_t end) {
        remove(start, end);
        regions[start] = end;
    }
    bool is_free(uint32_t start, uint32_t end) const {
        auto it = regions.lower_bound(start);
        if (it != regions.end() && it->first < end) return false;
        if (it != regions.begin()) {
            --it;
            if (it->second > start) return false;
        }
        return true;
    }
    // Top-down, as a 64-bit kernel places a compat task's mappings.
    uint32_t find(uint32_t len) const {
        uint64_t top = MMAP_TOP;
        for (auto it = regions.rbegin(); it != regions.rend(); ++it) {
            if (it->first >= top) continue;
            if (it->second <= top && top - it->second >= len) return static_cast<uint32_t>(top - len);
            top = it->first;
        }
        if (top >= uint64_t(MMAP_LOW) + len) return static_cast<uint32_t>(top - len);
        return 0;
    }
};

Space space;

// ---------------------------------------------------------------------------
// Dynarmic glue.

uint32_t tpidruro = 0, tpidrurw = 0;

class Cp15 final : public Dynarmic::A32::Coprocessor {
    using Reg = Dynarmic::A32::CoprocReg;
    static uint64_t nop(void*, uint32_t, uint32_t) { return 0; }
    static uint64_t counter(void*, uint32_t, uint32_t) {
        uint64_t v;
        asm volatile("mrs %0, cntvct_el0" : "=r"(v));
        return v;
    }

public:
    std::optional<Callback> CompileInternalOperation(bool, unsigned, Reg, Reg, Reg, unsigned) override { return std::nullopt; }
    CallbackOrAccessOneWord CompileSendOneWord(bool two, unsigned opc1, Reg n, Reg m, unsigned opc2) override {
        if (two || opc1 != 0) return std::monostate{};
        // The ARMv6 barrier operations (c7): DSB, DMB, ISB. The JIT's own
        // code orders memory like the guest's, nothing to do here.
        if (n == Reg::C7 && ((m == Reg::C10 && (opc2 == 4 || opc2 == 5)) || (m == Reg::C5 && opc2 == 4)))
            return Callback{&nop, std::nullopt};
        if (n == Reg::C13 && m == Reg::C0 && opc2 == 2) return &tpidrurw;
        return std::monostate{};
    }
    CallbackOrAccessTwoWords CompileSendTwoWords(bool, unsigned, Reg) override { return std::monostate{}; }
    CallbackOrAccessOneWord CompileGetOneWord(bool two, unsigned opc1, Reg n, Reg m, unsigned opc2) override {
        if (two || opc1 != 0 || n != Reg::C13 || m != Reg::C0) return std::monostate{};
        if (opc2 == 3) return &tpidruro;
        if (opc2 == 2) return &tpidrurw;
        return std::monostate{};
    }
    CallbackOrAccessTwoWords CompileGetTwoWords(bool two, unsigned opc, Reg m) override {
        // CNTPCT / CNTVCT.
        if (!two && (opc == 0 || opc == 1) && m == Reg::C14) return Callback{&counter, std::nullopt};
        return std::monostate{};
    }
    std::optional<Callback> CompileLoadWords(bool, bool, Reg, std::optional<uint8_t>) override { return std::nullopt; }
    std::optional<Callback> CompileStoreWords(bool, bool, Reg, std::optional<uint8_t>) override { return std::nullopt; }
};

constexpr auto HALT_SVC = Dynarmic::HaltReason::UserDefined1;

struct Env final : Dynarmic::A32::UserCallbacks {
    Dynarmic::A32::Jit* jit = nullptr;
    uint32_t swi = 0;

    // Reached when translated code's direct access faulted (or before the
    // first access): a guest access to unmapped memory ends here.
    void check(uint32_t a, size_t n, const char* what);
    template<typename T> T rd(uint32_t a) { check(a, sizeof(T), "read"); T v; memcpy(&v, g2h(a), sizeof v); return v; }
    template<typename T> void wr(uint32_t a, T v) { check(a, sizeof(T), "write"); memcpy(g2h(a), &v, sizeof v); }

    uint8_t MemoryRead8(uint32_t a) override { return rd<uint8_t>(a); }
    uint16_t MemoryRead16(uint32_t a) override { return rd<uint16_t>(a); }
    uint32_t MemoryRead32(uint32_t a) override { return rd<uint32_t>(a); }
    uint64_t MemoryRead64(uint32_t a) override { return rd<uint64_t>(a); }
    void MemoryWrite8(uint32_t a, uint8_t v) override { wr(a, v); }
    void MemoryWrite16(uint32_t a, uint16_t v) override { wr(a, v); }
    void MemoryWrite32(uint32_t a, uint32_t v) override { wr(a, v); }
    void MemoryWrite64(uint32_t a, uint64_t v) override { wr(a, v); }
    template<typename T> bool cas(uint32_t a, T v, T expected) {
        return __atomic_compare_exchange_n(reinterpret_cast<T*>(g2h(a)), &expected, v, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
    }
    bool MemoryWriteExclusive8(uint32_t a, uint8_t v, uint8_t e) override { return cas(a, v, e); }
    bool MemoryWriteExclusive16(uint32_t a, uint16_t v, uint16_t e) override { return cas(a, v, e); }
    bool MemoryWriteExclusive32(uint32_t a, uint32_t v, uint32_t e) override { return cas(a, v, e); }
    bool MemoryWriteExclusive64(uint32_t a, uint64_t v, uint64_t e) override { return cas(a, v, e); }

    void InterpreterFallback(uint32_t pc, size_t n) override { die("no translation for %zu instruction(s) at %#x", n, pc); }
    void CallSVC(uint32_t s) override {
        swi = s;
        jit->HaltExecution(HALT_SVC);
    }
    void ExceptionRaised(uint32_t pc, Dynarmic::A32::Exception e) override {
        die("guest exception %d at pc %#x", static_cast<int>(e), pc);
    }
    void AddTicks(uint64_t) override {}
    uint64_t GetTicksRemaining() override { return UINT64_MAX / 2; }
};

Env env;

void Env::check(uint32_t a, size_t n, const char* what) {
    auto it = space.regions.upper_bound(a);
    if (it != space.regions.begin()) {
        --it;
        if (a >= it->first && uint64_t(a) + n <= it->second) return;
    }
    fprintf(stderr, "nb-a32: guest %s of %zu bytes at unmapped %#x\n", what, n, a);
    if (jit) {
        auto& R = jit->Regs();
        for (int i = 0; i < 16; i++) fprintf(stderr, "  r%-2d %08x%s", i, R[i], i % 4 == 3 ? "\n" : "");
        fprintf(stderr, "  cpsr %08x\n", jit->Cpsr());
    }
    for (auto& [s, e] : space.regions) fprintf(stderr, "  mapped %08x-%08x\n", s, e);
    _exit(139);
}

// ---------------------------------------------------------------------------
// Paths.

std::string root;  // host directory for guest "/"
// --root-owner: files are reported as root's, as Nestbox's shim reports the
// guest's own owners (SP4). Old bionic trusts the property area only then.
bool root_owner = false;

std::string host_path(uint32_t gaddr) {
    const char* p = static_cast<const char*>(g2h(gaddr));
    if (p[0] == '/' && !root.empty() && strncmp(p, "/proc", 5) != 0) return root + p;
    return p;
}

// ---------------------------------------------------------------------------
// ELF loading and the initial stack (SP1 section 6 has Nestbox's own rules;
// these are the kernel's).

struct Image {
    uint32_t bias = 0, entry = 0, phdr = 0, phnum = 0, end = 0;
    std::string interp;
};

Image load_elf(const std::string& path, bool is_interp) {
    int fd = open(path.c_str(), O_RDONLY | O_CLOEXEC);
    if (fd < 0) die("cannot open %s: %s", path.c_str(), strerror(errno));
    Elf32_Ehdr eh;
    if (pread(fd, &eh, sizeof eh, 0) != sizeof eh || memcmp(eh.e_ident, ELFMAG, SELFMAG) != 0 ||
        eh.e_ident[EI_CLASS] != ELFCLASS32 || eh.e_machine != EM_ARM)
        die("%s is not a 32-bit ARM ELF file", path.c_str());
    std::vector<Elf32_Phdr> ph(eh.e_phnum);
    if (pread(fd, ph.data(), ph.size() * sizeof(Elf32_Phdr), eh.e_phoff) != ssize_t(ph.size() * sizeof(Elf32_Phdr)))
        die("%s: short program headers", path.c_str());

    Image img;
    uint32_t lo = UINT32_MAX, hi = 0;
    for (auto& p : ph) {
        if (p.p_type == PT_INTERP && !is_interp) {
            std::string s(p.p_filesz, '\0');
            pread(fd, s.data(), p.p_filesz, p.p_offset);
            img.interp = s.c_str();
        }
        if (p.p_type != PT_LOAD) continue;
        lo = std::min(lo, p.p_vaddr & ~(PAGE - 1));
        hi = std::max<uint32_t>(hi, page_up(uint64_t(p.p_vaddr) + p.p_memsz));
    }
    if (eh.e_type == ET_DYN) {
        uint32_t at = space.find(hi - lo);
        if (!at) die("no room for %s", path.c_str());
        img.bias = at - lo;
    }
    for (auto& p : ph) {
        if (p.p_type != PT_LOAD) continue;
        uint32_t start = (p.p_vaddr & ~(PAGE - 1)) + img.bias;
        uint32_t file_end = p.p_vaddr + p.p_filesz + img.bias;
        uint32_t mem_end = page_up(uint64_t(p.p_vaddr) + p.p_memsz + img.bias);
        int prot = (p.p_flags & PF_R ? PROT_READ : 0) | (p.p_flags & PF_W ? PROT_WRITE : 0);
        // Guest code is read by the translator, never run by the host: no
        // PROT_EXEC on the host side.
        uint32_t off = p.p_offset & ~(PAGE - 1);
        uint32_t map_len = page_up(file_end - start);
        if (p.p_filesz) {
            if (mmap(g2h(start), map_len, prot | PROT_WRITE, MAP_PRIVATE | MAP_FIXED, fd, off) == MAP_FAILED)
                die("map %s: %s", path.c_str(), strerror(errno));
            // Zero the rest of the last file page (the start of .bss).
            if (p.p_memsz > p.p_filesz) memset(g2h(file_end), 0, page_up(file_end) - file_end);
        }
        uint32_t anon = p.p_filesz ? page_up(file_end) : start;
        if (mem_end > anon &&
            mmap(g2h(anon), mem_end - anon, prot | PROT_WRITE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS, -1, 0) == MAP_FAILED)
            die("bss %s: %s", path.c_str(), strerror(errno));
        mprotect(g2h(start), mem_end - start, prot);
        space.add(start, mem_end);
        img.end = std::max(img.end, mem_end);
    }
    for (auto& p : ph)
        if (p.p_type == PT_PHDR) img.phdr = p.p_vaddr + img.bias;
    if (!img.phdr)
        for (auto& p : ph)
            if (p.p_type == PT_LOAD && p.p_offset == 0) img.phdr = p.p_vaddr + img.bias + eh.e_phoff;
    img.phnum = eh.e_phnum;
    img.entry = eh.e_entry + img.bias;
    close(fd);
    return img;
}

// HWCAP bits (arch/arm/include/uapi/asm/hwcap.h) for what Dynarmic runs.
constexpr uint32_t HWCAP = 1 | 2 | 4 | 16 | 64 | 128 | 4096 | 8192 | 32768 | 65536 | 131072 | 262144 | 524288 | 1048576;

uint32_t build_stack(const Image& exe, const Image* interp, const std::vector<std::string>& args, char** envp) {
    if (mmap(g2h(STACK_TOP - STACK_SIZE), STACK_SIZE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS, -1, 0) ==
        MAP_FAILED)
        die("stack: %s", strerror(errno));
    space.add(STACK_TOP - STACK_SIZE, STACK_TOP);
    uint32_t sp = STACK_TOP;
    auto push_str = [&](const std::string& s) {
        sp -= s.size() + 1;
        memcpy(g2h(sp), s.c_str(), s.size() + 1);
        return sp;
    };
    std::vector<uint32_t> argv, envv;
    for (auto& a : args) argv.push_back(push_str(a));
    for (char** e = envp; *e; ++e) envv.push_back(push_str(*e));
    uint32_t platform = push_str("v7l");
    uint32_t execfn = argv[0];
    sp &= ~15u;
    sp -= 16;
    uint32_t random = sp;
    for (int i = 0; i < 16; i++) static_cast<uint8_t*>(g2h(random))[i] = static_cast<uint8_t>(rand());

    std::vector<uint32_t> aux = {
        AT_PHDR, exe.phdr, AT_PHENT, sizeof(Elf32_Phdr), AT_PHNUM, exe.phnum, AT_PAGESZ, PAGE,
        AT_BASE, interp ? interp->bias : 0, AT_FLAGS, 0, AT_ENTRY, exe.entry,
        AT_UID, uint32_t(getuid()), AT_EUID, uint32_t(geteuid()), AT_GID, uint32_t(getgid()), AT_EGID, uint32_t(getegid()),
        AT_HWCAP, HWCAP, AT_HWCAP2, 0, AT_CLKTCK, 100, AT_PLATFORM, platform, AT_SECURE, 0,
        AT_RANDOM, random, AT_EXECFN, execfn, AT_NULL, 0,
    };
    std::vector<uint32_t> words;
    words.push_back(argv.size());
    words.insert(words.end(), argv.begin(), argv.end());
    words.push_back(0);
    words.insert(words.end(), envv.begin(), envv.end());
    words.push_back(0);
    words.insert(words.end(), aux.begin(), aux.end());
    sp -= words.size() * 4;
    sp &= ~15u;
    memcpy(g2h(sp), words.data(), words.size() * 4);
    return sp;
}

// ---------------------------------------------------------------------------
// Syscalls (spec section 3.4): the arm32 EABI numbers this spike needs.

struct Stats {
    uint64_t calls[0x200] = {};
    uint64_t other = 0;
} stats;

int32_t ts_to_guest(uint32_t g, const struct timespec& t) {
    if (!g) return 0;
    env.wr<int32_t>(g, static_cast<int32_t>(t.tv_sec));
    env.wr<int32_t>(g + 4, static_cast<int32_t>(t.tv_nsec));
    return 0;
}
struct timespec ts_from_guest(uint32_t g) {
    return {env.rd<int32_t>(g), env.rd<int32_t>(g + 4)};
}

// struct stat64 of 32-bit ARM EABI: 104 bytes.
void stat_to_guest(uint32_t g, const struct stat& s) {
    uint8_t b[104] = {};
    auto put32 = [&](int off, uint32_t v) { memcpy(b + off, &v, 4); };
    auto put64 = [&](int off, uint64_t v) { memcpy(b + off, &v, 8); };
    put64(0, s.st_dev);
    put32(12, static_cast<uint32_t>(s.st_ino));
    put32(16, s.st_mode);
    put32(20, s.st_nlink);
    put32(24, root_owner ? 0 : s.st_uid);
    put32(28, root_owner ? 0 : s.st_gid);
    put64(32, s.st_rdev);
    put64(48, s.st_size);
    put32(56, s.st_blksize);
    put64(64, s.st_blocks);
    put32(72, s.st_atim.tv_sec);
    put32(76, s.st_atim.tv_nsec);
    put32(80, s.st_mtim.tv_sec);
    put32(84, s.st_mtim.tv_nsec);
    put32(88, s.st_ctim.tv_sec);
    put32(92, s.st_ctim.tv_nsec);
    put64(96, s.st_ino);
    memcpy(g2h(g), b, sizeof b);
}

long fstatat_guest(int dirfd, uint32_t path, uint32_t out, int flags) {
    struct stat s;
    // fstat is fstatat(fd, "", AT_EMPTY_PATH): older kernels want "", not NULL.
    std::string hp = path ? host_path(path) : std::string();
    long r = raw(__NR_newfstatat, dirfd, reinterpret_cast<long>(hp.c_str()), reinterpret_cast<long>(&s), flags);
    if (r == 0) stat_to_guest(out, s);
    return r;
}

long iov_call(long nr, int fd, uint32_t giov, uint32_t n) {
    if (n > 1024) return -EINVAL;
    std::vector<struct iovec> v(n);
    for (uint32_t i = 0; i < n; i++) {
        v[i].iov_base = gp(env.rd<uint32_t>(giov + 8 * i));
        v[i].iov_len = env.rd<uint32_t>(giov + 8 * i + 4);
    }
    return raw(nr, fd, reinterpret_cast<long>(v.data()), n);
}

long sys_mmap2(uint32_t addr, uint32_t len, int prot, int flags, int fd, uint32_t pgoff) {
    if (!len) return -EINVAL;
    uint32_t size = page_up(len);
    uint32_t at;
    if (flags & MAP_FIXED) {
        if (addr & (PAGE - 1)) return -EINVAL;
        at = addr;
    } else if (addr && !(addr & (PAGE - 1)) && uint64_t(addr) + size <= MMAP_TOP && space.is_free(addr, addr + size)) {
        at = addr;
    } else {
        at = space.find(size);
        if (!at) return -ENOMEM;
    }
    int hflags = (flags & ~(MAP_FIXED_NOREPLACE | MAP_GROWSDOWN)) | MAP_FIXED;
    void* r = mmap(g2h(at), size, prot & ~PROT_EXEC, hflags, fd, off_t(pgoff) * PAGE);
    if (r == MAP_FAILED) return -errno;
    space.add(at, at + size);
    if (prot & PROT_EXEC) env.jit->InvalidateCacheRange(at, size);
    return at;
}

long sys_munmap(uint32_t addr, uint32_t len) {
    if (addr & (PAGE - 1)) return -EINVAL;
    uint32_t size = page_up(len);
    mmap(g2h(addr), size, PROT_NONE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    space.remove(addr, addr + size);
    env.jit->InvalidateCacheRange(addr, size);
    return 0;
}

long sys_brk(uint32_t want) {
    if (want <= space.brk_cur) return space.brk_cur;
    uint32_t old_top = page_up(space.brk_cur), new_top = page_up(want);
    if (new_top > old_top) {
        if (!space.is_free(old_top, new_top)) return space.brk_cur;
        if (mmap(g2h(old_top), new_top - old_top, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS, -1, 0) ==
            MAP_FAILED)
            return space.brk_cur;
        space.add(old_top, new_top);
    }
    space.brk_cur = want;
    return want;
}

long syscall32(uint32_t nr, std::array<uint32_t, 16>& R) {
    uint32_t a = R[0], b = R[1], c = R[2], d = R[3], e = R[4], f = R[5];
    if (nr < 0x200) stats.calls[nr]++; else stats.other++;
    switch (nr) {
    case 1:      // exit
    case 248:    // exit_group
        return raw(__NR_exit_group, a);
    case 3: return raw(__NR_read, a, reinterpret_cast<long>(gp(b)), c);
    case 4: return raw(__NR_write, a, reinterpret_cast<long>(gp(b)), c);
    case 5: {    // open
        std::string p = host_path(a);
        return raw(__NR_openat, AT_FDCWD, reinterpret_cast<long>(p.c_str()), b, c);
    }
    case 322: {  // openat
        std::string p = host_path(b);
        return raw(__NR_openat, int32_t(a), reinterpret_cast<long>(p.c_str()), c, d);
    }
    case 6: return raw(__NR_close, a);
    case 19: return raw(__NR_lseek, a, int32_t(b), c);
    case 140: {  // _llseek(fd, hi, lo, result, whence)
        long r = raw(__NR_lseek, a, (int64_t(b) << 32) | c, e);
        if (r < 0) return r;
        env.wr<int64_t>(d, r);
        return 0;
    }
    case 180: return raw(__NR_pread64, a, reinterpret_cast<long>(gp(b)), c, (int64_t(f) << 32) | e);
    case 145: return iov_call(__NR_readv, a, b, c);
    case 146: return iov_call(__NR_writev, a, b, c);
    case 41: return raw(__NR_dup, a);
    case 63: return raw(__NR_dup3, a, b, 0);
    case 54: return raw(__NR_ioctl, a, b, reinterpret_cast<long>(gp(c)));
    case 221: {  // fcntl64: the calls without structures
        switch (b) {
        case F_DUPFD: case F_GETFD: case F_SETFD: case F_GETFL: case F_SETFL: case F_DUPFD_CLOEXEC:
            return raw(__NR_fcntl, a, b, c);
        default: return -EINVAL;
        }
    }
    case 45: return sys_brk(a);
    case 192: return sys_mmap2(a, b, c, d, int32_t(e), f);
    case 91: return sys_munmap(a, b);
    case 125: {  // mprotect
        long r = raw(__NR_mprotect, reinterpret_cast<long>(g2h(a)), b, c & ~PROT_EXEC);
        if (r == 0 && (c & PROT_EXEC)) env.jit->InvalidateCacheRange(a, b);
        return r;
    }
    // madvise is not only advice: allocators rely on MADV_DONTNEED reading
    // back as zeros (calloc of reused memory went wrong without it).
    case 220: return raw(__NR_madvise, reinterpret_cast<long>(g2h(a)), b, c);
    case 219: return -ENOMEM;     // mincore: the fast path's probe finds no entry table
    case 163: return -ENOMEM;     // mremap: not in the spike
    case 195: return fstatat_guest(AT_FDCWD, a, b, 0);                    // stat64
    case 196: return fstatat_guest(AT_FDCWD, a, b, AT_SYMLINK_NOFOLLOW);  // lstat64
    case 197: return fstatat_guest(int32_t(a), 0, b, AT_EMPTY_PATH);      // fstat64
    case 327: return fstatat_guest(int32_t(a), b, c, d);                  // fstatat64
    case 33: {   // access
        std::string p = host_path(a);
        return raw(__NR_faccessat, AT_FDCWD, reinterpret_cast<long>(p.c_str()), b);
    }
    case 334: {  // faccessat
        std::string p = host_path(b);
        return raw(__NR_faccessat, int32_t(a), reinterpret_cast<long>(p.c_str()), c);
    }
    case 85: {   // readlink
        std::string p = host_path(a);
        return raw(__NR_readlinkat, AT_FDCWD, reinterpret_cast<long>(p.c_str()), reinterpret_cast<long>(gp(b)), c);
    }
    case 332: {  // readlinkat
        std::string p = host_path(b);
        return raw(__NR_readlinkat, int32_t(a), reinterpret_cast<long>(p.c_str()), reinterpret_cast<long>(gp(c)), d);
    }
    case 217: return raw(__NR_getdents64, a, reinterpret_cast<long>(gp(b)), c);  // same layout
    case 12: {   // chdir
        std::string p = host_path(a);
        return raw(__NR_chdir, reinterpret_cast<long>(p.c_str()));
    }
    case 183: {  // getcwd: the guest's view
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
    case 20: return raw(__NR_getpid);
    case 64: return raw(__NR_getppid);
    case 224: return raw(__NR_gettid);
    case 199: return raw(__NR_getuid);
    case 200: return raw(__NR_getgid);
    case 201: return raw(__NR_geteuid);
    case 202: return raw(__NR_getegid);
    case 256: return raw(__NR_gettid);  // set_tid_address: one thread
    case 67: case 174: case 175: case 186:  // sigaction, rt_sigaction, rt_sigprocmask, sigaltstack
        // No signals in the spike: report empty old values.
        if (nr == 174 && c) memset(g2h(c), 0, 20);
        if (nr == 175 && c) memset(g2h(c), 0, 8);
        if (nr == 67 && c) memset(g2h(c), 0, 16);
        return 0;
    case 37: return raw(__NR_kill, int32_t(a), b);
    case 268: return raw(__NR_tgkill, int32_t(a), int32_t(b), c);
    case 172:    // prctl: the name only
        if (a == PR_SET_NAME) return raw(__NR_prctl, a, reinterpret_cast<long>(gp(b)));
        return -EINVAL;
    case 263: {  // clock_gettime
        struct timespec t;
        long r = raw(__NR_clock_gettime, int32_t(a), reinterpret_cast<long>(&t));
        if (r == 0) ts_to_guest(b, t);
        return r;
    }
    case 78: {   // gettimeofday
        struct timespec t;
        raw(__NR_clock_gettime, CLOCK_REALTIME, reinterpret_cast<long>(&t));
        if (a) {
            env.wr<int32_t>(a, t.tv_sec);
            env.wr<int32_t>(a + 4, t.tv_nsec / 1000);
        }
        return 0;
    }
    case 162: {  // nanosleep
        struct timespec t = ts_from_guest(a), rem;
        long r = raw(__NR_nanosleep, reinterpret_cast<long>(&t), reinterpret_cast<long>(&rem));
        if (r == -EINTR && b) ts_to_guest(b, rem);
        return r;
    }
    case 240: {  // futex
        struct timespec t, *tp = nullptr;
        int op = b & 0x7f;
        if (d && (op == 0 || op == 9)) {  // FUTEX_WAIT, FUTEX_WAIT_BITSET
            t = ts_from_guest(d);
            tp = &t;
        }
        long arg4 = tp ? reinterpret_cast<long>(tp) : d;
        return raw(__NR_futex, reinterpret_cast<long>(g2h(a)), b, c, arg4, reinterpret_cast<long>(gp(e)), f);
    }
    case 122: {  // uname: same layout; a 32-bit machine name
        long r = raw(__NR_uname, reinterpret_cast<long>(g2h(a)));
        if (r == 0) strcpy(static_cast<char*>(g2h(a)) + 65 * 4, "armv8l");
        return r;
    }
    case 191: {  // ugetrlimit
        struct rlimit l;
        long r = raw(__NR_getrlimit, a, reinterpret_cast<long>(&l));
        if (r) return r;
        env.wr<uint32_t>(b, l.rlim_cur > 0xFFFFFFFFu ? 0xFFFFFFFFu : l.rlim_cur);
        env.wr<uint32_t>(b + 4, l.rlim_max > 0xFFFFFFFFu ? 0xFFFFFFFFu : l.rlim_max);
        return 0;
    }
    case 158: return raw(__NR_sched_yield);
    case 157: return raw(__NR_sched_getscheduler, int32_t(a));
    case 155: return raw(__NR_sched_getparam, int32_t(a), reinterpret_cast<long>(gp(b)));  // one int
    case 136: return raw(__NR_personality, a);
    // Sockets: sockaddr and int options have the same layout.
    case 281: return raw(__NR_socket, a, b, c);
    case 282: return raw(__NR_bind, a, reinterpret_cast<long>(gp(b)), c);
    case 283: return raw(__NR_connect, a, reinterpret_cast<long>(gp(b)), c);
    case 288: return raw(__NR_socketpair, a, b, c, reinterpret_cast<long>(gp(d)));
    case 290: return raw(__NR_sendto, a, reinterpret_cast<long>(gp(b)), c, d, reinterpret_cast<long>(gp(e)), f);
    case 292: return raw(__NR_recvfrom, a, reinterpret_cast<long>(gp(b)), c, d, reinterpret_cast<long>(gp(e)),
                         reinterpret_cast<long>(gp(f)));
    case 359: return raw(__NR_pipe2, reinterpret_cast<long>(gp(a)), b);
    case 363: {  // rt_tgsigqueueinfo: abort() raising SIGABRT; siginfo is 128 bytes on both
        return raw(__NR_rt_tgsigqueueinfo, int32_t(a), int32_t(b), c, reinterpret_cast<long>(gp(d)));
    }
    case 384: return raw(__NR_getrandom, reinterpret_cast<long>(gp(a)), b, c);
    case 0xf0002:  // cacheflush(start, end, flags)
        env.jit->InvalidateCacheRange(a, b - a);
        return 0;
    case 0xf0005:  // set_tls
        tpidruro = a;
        return 0;
    default:
        fprintf(stderr, "nb-a32: unhandled syscall %u (%#x %#x %#x) at pc %#x\n", nr, a, b, c, R[15]);
        return -ENOSYS;
    }
}

// ---------------------------------------------------------------------------

void install_filter() {
    // Allow syscalls whose instruction pointer is in [ZONE, ZONE + ZONE_SIZE);
    // kill the process for any other (spec section 3.7).
    constexpr uint32_t ip_lo = offsetof(struct seccomp_data, instruction_pointer);
    struct sock_filter f[] = {
        BPF_STMT(BPF_LD | BPF_W | BPF_ABS, ip_lo + 4),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, uint32_t(ZONE >> 32), 0, 3),
        BPF_STMT(BPF_LD | BPF_W | BPF_ABS, ip_lo),
        BPF_JUMP(BPF_JMP | BPF_JGE | BPF_K, uint32_t(ZONE_SIZE), 1, 0),
        BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
        BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS),
    };
    struct sock_fprog prog = {static_cast<unsigned short>(sizeof f / sizeof f[0]), f};
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) || prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog))
        die("seccomp: %s", strerror(errno));
}

// Signal returns. arm64 bionic leaves them to the kernel's vDSO trampoline,
// whose rt_sigreturn the zone filter refuses ("Bad system call" on the
// first handler that returns). Every host handler gets this trampoline in
// the zone instead (SA_RESTORER), Dynarmic's fault handler included.
extern "C" void nb_a32_restorer();
asm(R"(
    .text
    .globl nb_a32_restorer
    .type nb_a32_restorer, %function
nb_a32_restorer:
    mov x8, #139
    svc #0
)");

struct KernelSigaction {
    uint64_t handler, flags, restorer, mask;
};
constexpr uint64_t SA_RESTORER_FLAG = 0x04000000;

void fix_restorers() {
    for (int sig = 1; sig <= 64; sig++) {
        KernelSigaction cur{};
        if (raw(__NR_rt_sigaction, sig, 0, reinterpret_cast<long>(&cur), 8) != 0) continue;
        if (cur.handler <= 1 || (cur.flags & SA_RESTORER_FLAG)) continue;  // SIG_DFL, SIG_IGN, or done
        cur.flags |= SA_RESTORER_FLAG;
        cur.restorer = reinterpret_cast<uint64_t>(&nb_a32_restorer);
        raw(__NR_rt_sigaction, sig, reinterpret_cast<long>(&cur), 0, 8);
    }
}

double now() {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

}  // namespace

int main(int argc, char** argv, char** envp) {
    bool seccomp = false, show_stats = false;
    int i = 1;
    for (; i < argc && argv[i][0] == '-'; i++) {
        if (!strcmp(argv[i], "--root") && i + 1 < argc) root = argv[++i];
        else if (!strcmp(argv[i], "--seccomp")) seccomp = true;
        else if (!strcmp(argv[i], "--stats")) show_stats = true;
        else if (!strcmp(argv[i], "--root-owner")) root_owner = true;
        else die("unknown option %s", argv[i]);
    }
    if (i >= argc) die("usage: nb-a32 [--root DIR] [--seccomp] [--stats] PROGRAM [ARGS...]");
    while (!root.empty() && root.back() == '/') root.pop_back();

    if (mmap(reinterpret_cast<void*>(ARENA), ARENA_SIZE, PROT_NONE,
             MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE | MAP_FIXED_NOREPLACE, -1, 0) != reinterpret_cast<void*>(ARENA))
        die("cannot reserve the arena: %s", strerror(errno));
    if (seccomp) install_filter();
    if (getenv("NB_A32_SIGTEST")) {
        // Does a host signal handler return under the filter? (spec 3.7)
        signal(SIGUSR1, [](int) { write(2, "nb-a32: in handler\n", 19); });
        fix_restorers();
        raise(SIGUSR1);
        fputs("nb-a32: returned from handler\n", stderr);
    }

    std::vector<std::string> args(argv + i, argv + argc);
    std::string exe_path = args[0][0] == '/' && !root.empty() ? root + args[0] : args[0];
    Image exe = load_elf(exe_path, false);
    space.brk_start = space.brk_cur = exe.end;
    Image interp;
    bool has_interp = !exe.interp.empty();
    if (has_interp) interp = load_elf(root + exe.interp, true);
    uint32_t sp = build_stack(exe, has_interp ? &interp : nullptr, args, envp);

    auto monitor = std::make_unique<Dynarmic::ExclusiveMonitor>(1);
    Dynarmic::A32::UserConfig cfg;
    cfg.callbacks = &env;
    cfg.global_monitor = monitor.get();
    cfg.fastmem_pointer = ARENA;
    cfg.fastmem_exclusive_access = true;
    cfg.coprocessors[15] = std::make_shared<Cp15>();
    cfg.enable_cycle_counting = false;
    cfg.code_cache_size = 64u << 20;
    Dynarmic::A32::Jit jit(cfg);
    env.jit = &jit;
    fix_restorers();  // Dynarmic's fastmem fault handler is installed now

    uint32_t entry = has_interp ? interp.entry : exe.entry;
    jit.Regs().fill(0);
    jit.Regs()[13] = sp;
    jit.Regs()[15] = entry & ~1u;
    jit.SetCpsr(0x10 | (entry & 1 ? 0x20 : 0));  // user mode, Thumb if the entry says so
    jit.SetFpscr(0);

    double t0 = now();
    uint64_t svcs = 0;
    bool trace = getenv("NB_A32_TRACE") != nullptr;
    if (trace) {
        fprintf(stderr, "[a32] exe %#x-%#x entry %#x, interp bias %#x entry %#x\n", exe.bias, exe.end, exe.entry,
                interp.bias, interp.entry);
    }
    for (;;) {
        Dynarmic::HaltReason hr = jit.Run();
        if (Dynarmic::Has(hr, HALT_SVC)) {
            jit.ClearHalt(HALT_SVC);
            auto& R = jit.Regs();
            uint32_t nr = R[7];
            svcs++;
            if (show_stats && (nr == 1 || nr == 248)) {
                fprintf(stderr, "nb-a32: %.3f s, %llu syscalls\n", now() - t0, static_cast<unsigned long long>(svcs));
                for (int n = 0; n < 0x200; n++)
                    if (stats.calls[n]) fprintf(stderr, "  %3d: %llu\n", n, static_cast<unsigned long long>(stats.calls[n]));
            }
            uint32_t a0 = R[0], a1 = R[1], a2 = R[2], a4 = R[4];
            long res = syscall32(nr, R);
            if (trace) {
                fprintf(stderr, "[a32] %u(%#x, %#x, %#x) = %ld (%#lx) pc %#x\n", nr, a0, a1, a2, res, res, R[15]);
                if (nr == 192 && int32_t(a4) >= 0 && res > 0 && res < 0xFFFFF000) {
                    char link[64], path[512];
                    snprintf(link, sizeof link, "/proc/self/fd/%d", int32_t(a4));
                    ssize_t n = readlink(link, path, sizeof path - 1);
                    if (n > 0) fprintf(stderr, "[a32]   %#lx-%#lx %.*s\n", res, res + page_up(a1), int(n), path);
                }
            }
            R[0] = static_cast<uint32_t>(res);
            continue;
        }
        die("unexpected halt %#x at pc %#x", static_cast<unsigned>(hr), jit.Regs()[15]);
    }
}
