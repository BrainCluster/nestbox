// nb-a32: runs a 32-bit ARM Linux process inside a 64-bit one
// (docs/specs/arm32-translation.md). Shared declarations.
#pragma once

#include <dynarmic/interface/A32/a32.h>
#include <dynarmic/interface/A32/config.h>
#include <dynarmic/interface/A32/coprocessor.h>
#include <dynarmic/interface/exclusive_monitor.h>

#include <stdint.h>
#include <string.h>
#include <pthread.h>
#include <sys/types.h>
#include <time.h>

#include <array>
#include <atomic>
#include <bitset>
#include <map>
#include <set>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

namespace a32 {

// ---------------------------------------------------------------------------
// Layout (spec sections 3.3 and 3.7).

constexpr uint64_t ARENA = 0x40'0000'0000ULL;
constexpr uint64_t ARENA_SIZE = 1ULL << 32;
constexpr uint32_t PAGE = 4096;
constexpr uint32_t VECTORS = 0xFFFF'0000;     // the kuser helper page
constexpr uint32_t STACK_TOP = 0xFFFE'0000;
constexpr uint32_t STACK_SIZE = 8u << 20;
constexpr uint32_t MMAP_TOP = STACK_TOP - STACK_SIZE - (16u << 20);
constexpr uint32_t MMAP_LOW = 0x0001'0000;
// Where the kernel's legacy, bottom-up layout starts mappings for a 32-bit
// process (TASK_UNMAPPED_BASE): Space::bottom_up.
constexpr uint32_t MMAP_LEGACY_BASE = 0x4000'0000;
constexpr uint64_t ZONE = 0x30'0000'0000ULL;  // this program (nb_abi::ZONE_BASE_A32)
constexpr uint64_t ZONE_SIZE = 64ULL << 20;
constexpr uint32_t SHIM_ZONE = 0xBF00'0000;   // the arm32 shim's zone (SP1)
constexpr uint32_t SHIM_ZONE_SIZE = 0x0100'0000;

inline void* g2h(uint32_t a) { return reinterpret_cast<void*>(ARENA + a); }
inline long hp(uint32_t a) { return a ? static_cast<long>(ARENA + a) : 0; }  // host pointer or NULL
inline uint32_t page_up(uint64_t v) { return static_cast<uint32_t>((v + PAGE - 1) & ~uint64_t(PAGE - 1)); }

template<typename T> inline T rd(uint32_t a) { T v; memcpy(&v, g2h(a), sizeof v); return v; }
template<typename T> inline void wr(uint32_t a, T v) { memcpy(g2h(a), &v, sizeof v); }

[[noreturn]] void die(const char* fmt, ...) __attribute__((format(printf, 1, 2)));
void logf(const char* fmt, ...) __attribute__((format(printf, 1, 2)));
extern bool trace;
// clock_gettime through the host's vDSO; 0 or -errno (main.cpp).
int host_clock_gettime(clockid_t id, struct timespec* ts);
// Finds the container's log (main.cpp); true once found. Until then
// messages go to stderr. Called on syscalls while `log_ready` is false.
bool log_init();
extern bool log_ready;
// With `trace`: only these syscall numbers, when `trace_some`.
extern bool trace_some;
// With `trace`: only calls that took at least this long (`ms=N` in the file).
extern long trace_min_us;
extern std::bitset<512> trace_only;

// A raw arm64 syscall: -errno on failure.
long raw(long n, long a = 0, long b = 0, long c = 0, long d = 0, long e = 0, long f = 0);
// The same, but returns -EINTR without making the call when a guest signal
// is waiting for this thread, and when one arrives before the call starts
// (signals.cpp; QEMU's safe_syscall).
long safe(long n, long a = 0, long b = 0, long c = 0, long d = 0, long e = 0, long f = 0);

// ---------------------------------------------------------------------------
// Guest address space (memory.cpp).

struct Region {
    uint32_t end;
    int prot;  // the guest's PROT_* (the host mapping never has PROT_EXEC)
};

class Space {
public:
    std::mutex lock;
    std::map<uint32_t, Region> regions;  // start -> region
    // The kernel's legacy layout (mappings from MMAP_LEGACY_BASE upwards),
    // chosen as the kernel does: the stack limit was unlimited at exec.
    // Android 4.4's guests get it (nb_abi::PROFILE_LEGACY_MMAP: Unity 3's
    // linker refuses libraries at 0x80000000 or above).
    bool bottom_up = false;
    uint32_t brk_start = 0, brk_cur = 0;
    // The guest's RLIMIT_AS (card Y8): applied to guest mappings here, never
    // to nb-a32, whose arena and code caches would not fit under a guest's
    // limit (7.1's mediaextractor sets one: bad_alloc in nb-a32).
    uint64_t as_cur = UINT64_MAX, as_max = UINT64_MAX;
    // Whether `more` bytes more of guest mappings stay within as_cur.
    bool fits(uint64_t more) const;
    // Card Y10: writable and executable pages that code was translated
    // from, write-protected on the host so that a write without cacheflush
    // reaches Env::store, which drops their code (code_write).
    std::set<uint32_t> code_pages;
    std::atomic<uint32_t> n_code_pages{0};
    // Guest buffers a syscall is writing into now (KernelWrite), with
    // whether code was translated from them meanwhile.
    struct InFlight {
        uint64_t start, end;  // whole pages
        bool fetched;
    };
    std::vector<InFlight*> kwrites;
    // The same pages as bits, for the host fault handler (no lock there):
    // nb-a32's own writes into them fault on the host (code_fault).
    std::atomic<uint64_t> code_bits[(1ull << 32) / PAGE / 64] = {};
    bool is_code_page(uint32_t a) const {
        return code_bits[a / PAGE / 64].load(std::memory_order_relaxed) >> (a / PAGE % 64) & 1;
    }
    void mark_code(uint32_t page, bool on) {
        uint64_t b = 1ull << (page / PAGE % 64);
        if (on) code_bits[page / PAGE / 64].fetch_or(b, std::memory_order_relaxed);
        else code_bits[page / PAGE / 64].fetch_and(~b, std::memory_order_relaxed);
    }
    // Code fetch from `a` (lock not held): executable? Protects the page
    // first when it is also writable.
    bool fetch(uint32_t a);
    // [start, end) changed mapping or protection: forget its code pages
    // (lock held; the new host protection is already set).
    void forget_code(uint32_t start, uint32_t end);

    void remove(uint32_t start, uint32_t end);
    void add(uint32_t start, uint32_t end, int prot);
    void protect(uint32_t start, uint32_t end, int prot);
    bool is_free(uint32_t start, uint32_t end) const;
    uint32_t find(uint32_t len) const;
    // Whether [a, a + n) is mapped with all of `need` (PROT_READ/WRITE).
    bool allows(uint32_t a, uint32_t n, int need);
    // Whether any page of [start, end) is mapped executable (lock held):
    // only those can have translated code to invalidate.
    bool any_exec(uint32_t start, uint32_t end) const;
};
extern Space space;

long sys_mmap2(uint32_t addr, uint32_t len, int prot, int flags, int fd, uint32_t pgoff);
long sys_munmap(uint32_t addr, uint32_t len);
long sys_mprotect(uint32_t addr, uint32_t len, int prot);
long sys_mremap(uint32_t old, uint32_t old_len, uint32_t new_len, int flags, uint32_t new_addr);
long sys_brk(uint32_t want);
void map_vectors();
// /proc/self/maps as the guest sees it, in a memfd (or -errno).
long guest_maps_fd();
void invalidate_all(uint32_t start, uint32_t len);
// Card Y10's page protection (Space::fetch), on unless NB_A32_SMC=0 or an
// `a32-no-smc` file in the container turns it off.
extern bool smc_protect;
// Measuring translation (container file `a32-stats`, main.cpp): see
// stats_code_read and stats_log in thread.cpp.
extern bool stats_on;
// Guest code translated differently from what memory holds at a: the
// word to translate instead of w, for apps' own races (quirks.cpp).
std::optional<uint32_t> quirk_code(uint32_t a, uint32_t w);
struct Thread;
void stats_log(Thread* t, const char* why);
void stats_log_all();

// Applies the ranges other threads queued for this one (its own thread).
struct Thread;
void apply_invalidations(Thread* t);
// A guest write to [a, a + n) about to happen (Env::store, syscalls):
// unprotects code pages in it and drops their code (card Y10).
void code_write(uint32_t a, uint32_t n);
// Guest buffers a syscall is about to write into, for its duration (card
// Y10). Their code pages are released first, and no other thread's
// translation protects them again until the call is done: the kernel would
// stop copying at such a page, and a read() would return short with no
// error (Mono runs code from malloc'd pages, next to apps' buffers). Code
// translated from them meanwhile is invalidated at the end.
class KernelWrite {
public:
    KernelWrite() = default;
    KernelWrite(const KernelWrite&) = delete;
    KernelWrite& operator=(const KernelWrite&) = delete;
    ~KernelWrite();
    void add(uint32_t a, uint32_t n);

private:
    static constexpr int MAX = 8;
    Space::InFlight ranges[MAX];
    int n = 0;
};

// Releases every code page (a syscall's kernel write into one failed with
// EFAULT); true if there were any.
bool release_code_pages();
// Host fault handler: a write fault at host address `addr` hit a code page
// nb-a32 protected (a store racing with another thread's translation of
// that page, or nb-a32 writing a syscall's result or a signal frame).
// Unprotects it, queues its code_write for the thread, and returns true:
// the write is then made again.
bool code_fault(uint64_t addr);
// Makes the code_writes code_fault queued (run loop).
void flush_code_faults(Thread* t);

// ---------------------------------------------------------------------------
// Threads (thread.cpp) and the JIT.

constexpr auto HALT_SVC = Dynarmic::HaltReason::UserDefined1;
constexpr auto HALT_SIGNAL = Dynarmic::HaltReason::UserDefined2;
constexpr auto HALT_FAULT = Dynarmic::HaltReason::UserDefined3;
// Another thread queued code ranges to invalidate (Thread::inval): a Jit
// is only changed by its own thread.
constexpr auto HALT_INVAL = Dynarmic::HaltReason::UserDefined4;
constexpr auto HALT_MEM = Dynarmic::HaltReason::MemoryAbort;
// A debugging sample (SIGURG to the process while the guest has no handler
// for it): every thread logs its guest registers to a32.log.
constexpr auto HALT_SAMPLE = Dynarmic::HaltReason::UserDefined5;
// Set by the SIGURG handler; the thread that sees it halts the others.
extern std::atomic<bool> sample_request;
void on_sample(int sig, siginfo_t* info, void* ucv);
// The run loop's part of a sample: logs this thread's registers.
void take_sample(Thread* t);

struct Thread;
extern std::atomic<bool> ahead_recording;
void ahead_record(Thread* t, uint64_t location);
// Zygote's main thread is in Jit::Precompile; the blocks it translated so.
extern thread_local bool ahead_translating;
extern size_t ahead_blocks;

struct Env final : Dynarmic::A32::UserCallbacks {
    Thread* t = nullptr;
    uint32_t swi = 0;
    void fault(uint32_t addr, bool write);
    template<typename T> T load(uint32_t a);
    template<typename T> void store(uint32_t a, T v);
    template<typename T> bool cas(uint32_t a, T v, T expected);

    std::optional<uint32_t> MemoryReadCode(uint32_t a) override;
    uint8_t MemoryRead8(uint32_t a) override;
    uint16_t MemoryRead16(uint32_t a) override;
    uint32_t MemoryRead32(uint32_t a) override;
    uint64_t MemoryRead64(uint32_t a) override;
    void MemoryWrite8(uint32_t a, uint8_t v) override;
    void MemoryWrite16(uint32_t a, uint16_t v) override;
    void MemoryWrite32(uint32_t a, uint32_t v) override;
    void MemoryWrite64(uint32_t a, uint64_t v) override;
    bool MemoryWriteExclusive8(uint32_t a, uint8_t v, uint8_t e) override;
    bool MemoryWriteExclusive16(uint32_t a, uint16_t v, uint16_t e) override;
    bool MemoryWriteExclusive32(uint32_t a, uint32_t v, uint32_t e) override;
    bool MemoryWriteExclusive64(uint32_t a, uint64_t v, uint64_t e) override;
    void InterpreterFallback(uint32_t pc, size_t n) override;
    void CallSVC(uint32_t s) override;
    void ExceptionRaised(uint32_t pc, Dynarmic::A32::Exception e) override;
    void BlockTranslated(uint64_t location) override {
        if (ahead_recording.load(std::memory_order_relaxed)) ahead_record(t, location);
        if (ahead_translating) ahead_blocks++;
    }
    void AddTicks(uint64_t) override {}
    uint64_t GetTicksRemaining() override { return UINT64_MAX / 2; }
};

// A guest siginfo, as the arm32 kernel lays it out (128 bytes).
struct SigInfo32 {
    uint8_t b[128];
};

struct GuestAltStack {
    uint32_t sp = 0, flags = 2 /* SS_DISABLE */, size = 0;
};

struct Thread {
    int tid = 0;
    size_t cpu = 0;  // the exclusive monitor's processor id
    Env env;
    std::shared_ptr<Dynarmic::A32::Coprocessor> cp15;
    std::unique_ptr<Dynarmic::A32::Jit> jit;
    // Code ranges other threads asked this one to invalidate (HALT_INVAL).
    std::mutex inval_lock;
    std::vector<std::pair<uint32_t, uint32_t>> inval;
    // Code pages code_fault unprotected on this thread, not yet code_written
    // (a count past the array: release them all).
    static constexpr uint32_t FAULTED = 16;
    uint32_t faulted[FAULTED];
    std::atomic<uint32_t> n_faulted{0};
    // The host thread, for threads sys_clone made (joined by reap_threads
    // before the Jit is freed); the process's first thread has none.
    pthread_t host{};
    bool joinable = false;
    // stats_on: instructions this thread translated (one bit per halfword
    // of the guest's address space) and the counts stats_log reports.
    uint8_t* seen = nullptr;
    uint64_t st_new = 0, st_other = 0, st_self = 0;
    // ahead_recording: the blocks this thread translated (location
    // descriptors), published by rec_n.
    uint64_t* rec = nullptr;
    std::atomic<uint32_t> rec_n{0};
    // rec_n when the thread first named itself: the blocks before are its
    // start (bionic's and ART's thread start), recorded as role "+start".
    uint32_t rec_named = UINT32_MAX;
    // CP15's thread registers, in the Jit's state (Cp15 in thread.cpp).
    uint32_t& tpidruro() const { return jit->CoprocUser()[0]; }
    uint32_t& tpidrurw() const { return jit->CoprocUser()[1]; }
    uint32_t clear_tid = 0;           // set_tid_address / CLONE_CHILD_CLEARTID
    uint32_t robust_list = 0;
    uint64_t mask = 0;                // the guest's blocked signals (bit n-1 = signal n)
    GuestAltStack altstack;
    // Signals waiting for delivery, written by the host handler.
    std::atomic<uint32_t> pending{0};  // nonzero: look at the queue
    bool has_deferred = false;          // signals taken from the queue, not yet delivered
    static constexpr int QUEUE = 64;
    SigInfo32 queue[QUEUE];
    std::atomic<uint32_t> q_head{0}, q_tail{0};
    // A synchronous fault found by a memory callback or an exception.
    int fault_sig = 0, fault_code = 0;
    uint32_t fault_addr = 0, fault_pc = 0;
    bool fault_pc_valid = false, fault_write = false;
};

extern thread_local Thread* self;

// The process's code cache, which all its threads' Jits run (spec 9.10):
// null with NB_A32_PRIVATE set (one per thread, to compare). Then there are
// no spares and no idle threads either: a new thread starts with everything
// the process has translated.
extern std::shared_ptr<Dynarmic::A32::SharedCode> shared_code;

// Translating ahead (ahead.cpp, spec section 9.4).
extern bool is_zygote;                    // this process is a zygote (`--zygote`)
extern std::atomic<bool> ahead_recording;  // a zygote child's first seconds
// The container's directory (main.cpp), empty outside one.
std::string container_dir();
void ahead_fork_child();                   // in a fork's child, when the parent was zygote
void ahead_record(Thread* t, uint64_t location);
void ahead_check();                        // dumps the record once its time is up
void ahead_thread_exit(Thread* t);
void ahead_free(Thread* t);
// Zygote's main thread about to wait for its next request: whether there is
// work to do first (the call then goes through the run loop), and the work.
bool ahead_wanted(Thread* t);
void ahead_idle(Thread* t);
// Spares: threads made in zygote, with blocks of a thread role translated
// ahead; a zygote child's thread takes the one for its role when it names
// itself (ahead_named, returning the thread it now is).
Thread* new_spare_thread();
Thread* adopt_spare(Thread* old, Thread* spare);
bool ahead_spares_left();
Thread* ahead_named(Thread* t);
// A zygote child's new thread starts as a start spare, when one is left
// (translated ahead with threads' start code), or null.
Thread* ahead_start_spare();
bool ahead_cpu_reserved(size_t cpu);
void ahead_for_each_spare(void (*f)(Thread*, void*), void* arg);

Thread* new_thread(const std::array<uint32_t, 16>& regs, uint32_t cpsr, const Thread* parent);
[[noreturn]] void run(Thread* t);
long sys_clone(uint32_t flags, uint32_t stack, uint32_t ptid, uint32_t tls, uint32_t ctid);
[[noreturn]] void thread_exit(int code);
long sys_fork(bool vfork);
long sys_execve(uint32_t path, uint32_t argv, uint32_t envp);
void for_each_thread(void (*f)(Thread*, void*), void* arg);
// Threads that exited, kept with their Jits for the next new threads
// (thread.cpp, reap_threads): they get invalidations as live ones do.
void for_each_idle_thread(void (*f)(Thread*, void*), void* arg);
void process_lock();
void process_unlock();

// ---------------------------------------------------------------------------
// Signals (signals.cpp).

struct GuestSigaction {
    uint32_t handler = 0, flags = 0, restorer = 0;
    uint64_t mask = 0;
};

void signals_init();
void install_host_handlers();
long sys_rt_sigaction(int sig, uint32_t act, uint32_t old, uint32_t size);
long sys_sigaction_old(int sig, uint32_t act, uint32_t old);
long sys_rt_sigprocmask(int how, uint32_t set, uint32_t old, uint32_t size);
long sys_sigprocmask_old(int how, uint32_t set, uint32_t old);
long sys_sigaltstack(uint32_t ss, uint32_t old);
long sys_rt_sigsuspend(uint32_t set, uint32_t size);
long sys_rt_sigtimedwait(uint32_t set, uint32_t info, uint32_t ts, uint32_t size);
long sys_rt_sigpending(uint32_t set, uint32_t size);
void sys_rt_sigreturn();
void sys_sigreturn();
// Delivers what is waiting for the current thread (signals, faults).
bool deliver_pending();
// Raises a signal in the guest of this thread now (SIGSYS from the filter).
void deliver_now(const SigInfo32& info);
// After a call failed with -EINTR: whether to make it again, because no
// guest handler ran (the host handler only woke it).
bool interrupted_for_nothing();
void host_siginfo_to_guest(const siginfo_t& h, SigInfo32& g);
void guest_siginfo_to_host(const SigInfo32& g, siginfo_t& h);
uint64_t guest_mask_of(const sigset_t& s);
sigset_t host_mask_of(uint64_t m);
void apply_mask(uint64_t guest_mask);

// ---------------------------------------------------------------------------
// The guest's seccomp filter (filter.cpp, spec section 3.1).

struct Filter {
    std::vector<uint64_t> prog;  // struct sock_filter, 8 bytes each
};
extern Filter guest_filter;
enum class Verdict { Allow, Trap, Errno, Kill };
Verdict filter_check(uint32_t nr, uint32_t pc, const std::array<uint32_t, 16>& R, int* data);
long install_guest_filter(uint32_t fprog);
int filter_fd_for_exec();
void filter_load_fd(int fd);

// ---------------------------------------------------------------------------
// Syscalls (syscalls.cpp).

struct SysResult {
    long value;
    bool restart_insn;  // make the SVC again (SA_RESTART after a signal)
};
// Handles the SVC the current thread stopped at.
void do_syscall(Thread* t);
long syscall32(Thread* t, uint32_t nr, std::array<uint32_t, 16>& R);

// ---------------------------------------------------------------------------
// Startup (main.cpp, elf.cpp).

struct Image {
    uint32_t bias = 0, entry = 0, phdr = 0, phnum = 0, end = 0;
    std::string interp;
};
Image load_elf(const std::string& path, bool is_interp);
uint32_t build_stack(const Image& exe, const Image* interp, const std::vector<std::string>& args,
                     char** envp, const std::string& execfn);
extern std::vector<uint32_t> guest_auxv;
// The guest's argument strings: start and length (build_stack).
struct ArgBlock {
    uint32_t start = 0, len = 0;
};
extern ArgBlock guest_args;
// The guest's initial stack pointer: `startstack` in /proc/self/stat, by
// which bionic finds the main thread's stack in /proc/self/maps.
extern uint32_t guest_start_stack;
// Copies the guest's argument strings, if it changed them, over nb-a32's
// own matching ones, so that /proc/<pid>/cmdline shows the guest's new name
// (main.cpp; called on each syscall).
void sync_cmdline();
extern std::string self_exe;  // host path of nb-a32
extern std::string root;      // --root: host directory for guest "/" (tests)
extern bool root_owner;
std::string host_path(uint32_t gaddr);

}  // namespace a32
