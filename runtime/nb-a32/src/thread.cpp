// Guest threads, fork and exec (spec section 3.6), and the JIT's callbacks.
#include "a32.h"

#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/futex.h>
#include <pthread.h>
#include <semaphore.h>
#include <signal.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <unistd.h>

namespace a32 {

thread_local Thread* self = nullptr;

namespace {

constexpr size_t MAX_THREADS = 512;
constexpr size_t IDLE_MAX = 8;  // exited threads kept for their Jits

struct Process {
    std::mutex lock;
    std::vector<Thread*> threads;
    std::vector<size_t> free_cpus;
    // Threads that have exited: their host threads may still be running
    // their last instructions, in code their Jit owns.
    std::vector<Thread*> exited;
    // Exited threads, joined, whose Jits (and the code in them) the next
    // new threads take: zygote stops its four daemon threads before every
    // fork and starts them again after it, and apps start threads in
    // pools; each would translate the same code again. Their cpu ids stay
    // theirs.
    std::vector<Thread*> idle;
    Dynarmic::ExclusiveMonitor monitor{MAX_THREADS};
    Process() {
        for (size_t i = MAX_THREADS; i-- > 0;) free_cpus.push_back(i);
    }
};
Process& proc() {
    static Process* p = new Process;  // never destroyed: threads outlive main
    return *p;
}

class Cp15 final : public Dynarmic::A32::Coprocessor {
    using Reg = Dynarmic::A32::CoprocReg;
    // A word of the running Jit's state (Jit::CoprocUser), by number: the
    // code is not one thread's.
    static uint32_t* word(uintptr_t n) { return reinterpret_cast<uint32_t*>(n); }
    static constexpr uintptr_t URO = 0, URW = 1;  // Thread::tpidruro, tpidrurw
    static uint64_t barrier(void*, uint32_t, uint32_t) {
        asm volatile("dmb ish" ::: "memory");
        return 0;
    }
    static uint64_t counter(void*, uint32_t, uint32_t) {
        uint64_t v;
        asm volatile("mrs %0, cntvct_el0" : "=r"(v));
        return v;
    }

public:
    std::optional<Callback> CompileInternalOperation(bool, unsigned, Reg, Reg, Reg, unsigned) override { return std::nullopt; }
    CallbackOrAccessOneWord CompileSendOneWord(bool two, unsigned opc1, Reg n, Reg m, unsigned opc2) override {
        if (two || opc1 != 0) return std::monostate{};
        // ARMv6 barriers (c7): DSB, DMB, ISB, as code built for ARMv6 (and
        // Mono in old Unity games, which never uses DMB) writes them. A
        // host barrier: the call keeps this thread's accesses in program
        // order around it, and without one other cores saw them out of
        // order (Temple Run's data came out corrupt on 8-core phones).
        if (n == Reg::C7 && ((m == Reg::C10 && (opc2 == 4 || opc2 == 5)) || (m == Reg::C5 && opc2 == 4)))
            return Callback{&barrier, std::nullopt};
        if (n == Reg::C13 && m == Reg::C0 && opc2 == 2) return word(URW);
        return std::monostate{};
    }
    CallbackOrAccessTwoWords CompileSendTwoWords(bool, unsigned, Reg) override { return std::monostate{}; }
    CallbackOrAccessOneWord CompileGetOneWord(bool two, unsigned opc1, Reg n, Reg m, unsigned opc2) override {
        if (two || opc1 != 0 || n != Reg::C13 || m != Reg::C0) return std::monostate{};
        if (opc2 == 3) return word(URO);
        if (opc2 == 2) return word(URW);
        return std::monostate{};
    }
    CallbackOrAccessTwoWords CompileGetTwoWords(bool two, unsigned opc, Reg m) override {
        if (!two && (opc == 0 || opc == 1) && m == Reg::C14) return Callback{&counter, std::nullopt};
        return std::monostate{};
    }
    std::optional<Callback> CompileLoadWords(bool, bool, Reg, std::optional<uint8_t>) override { return std::nullopt; }
    std::optional<Callback> CompileStoreWords(bool, bool, Reg, std::optional<uint8_t>) override { return std::nullopt; }
};

// The shared code cache's callbacks: the calling thread's own.
struct SharedEnv final : Dynarmic::A32::UserCallbacks {
    std::optional<uint32_t> MemoryReadCode(uint32_t a) override { return self->env.MemoryReadCode(a); }
    uint8_t MemoryRead8(uint32_t a) override { return self->env.MemoryRead8(a); }
    uint16_t MemoryRead16(uint32_t a) override { return self->env.MemoryRead16(a); }
    uint32_t MemoryRead32(uint32_t a) override { return self->env.MemoryRead32(a); }
    uint64_t MemoryRead64(uint32_t a) override { return self->env.MemoryRead64(a); }
    void MemoryWrite8(uint32_t a, uint8_t v) override { self->env.MemoryWrite8(a, v); }
    void MemoryWrite16(uint32_t a, uint16_t v) override { self->env.MemoryWrite16(a, v); }
    void MemoryWrite32(uint32_t a, uint32_t v) override { self->env.MemoryWrite32(a, v); }
    void MemoryWrite64(uint32_t a, uint64_t v) override { self->env.MemoryWrite64(a, v); }
    bool MemoryWriteExclusive8(uint32_t a, uint8_t v, uint8_t e) override { return self->env.MemoryWriteExclusive8(a, v, e); }
    bool MemoryWriteExclusive16(uint32_t a, uint16_t v, uint16_t e) override { return self->env.MemoryWriteExclusive16(a, v, e); }
    bool MemoryWriteExclusive32(uint32_t a, uint32_t v, uint32_t e) override { return self->env.MemoryWriteExclusive32(a, v, e); }
    bool MemoryWriteExclusive64(uint32_t a, uint64_t v, uint64_t e) override { return self->env.MemoryWriteExclusive64(a, v, e); }
    void InterpreterFallback(uint32_t pc, size_t n) override { self->env.InterpreterFallback(pc, n); }
    void CallSVC(uint32_t s) override { self->env.CallSVC(s); }
    void ExceptionRaised(uint32_t pc, Dynarmic::A32::Exception e) override { self->env.ExceptionRaised(pc, e); }
    void BlockTranslated(uint64_t location) override { self->env.BlockTranslated(location); }
    void AddTicks(uint64_t) override {}
    uint64_t GetTicksRemaining() override { return UINT64_MAX / 2; }
};

}  // namespace

std::shared_ptr<Dynarmic::A32::SharedCode> shared_code;

void process_lock() { proc().lock.lock(); }
void process_unlock() { proc().lock.unlock(); }

void for_each_thread(void (*f)(Thread*, void*), void* arg) {
    std::lock_guard g(proc().lock);
    for (Thread* t : proc().threads) f(t, arg);
}

void for_each_idle_thread(void (*f)(Thread*, void*), void* arg) {
    std::lock_guard g(proc().lock);
    // Exited ones too: they become idle without a look at what was
    // invalidated in between.
    for (Thread* t : proc().exited) f(t, arg);
    for (Thread* t : proc().idle) f(t, arg);
}

// ---------------------------------------------------------------------------
// Memory callbacks: reached when translated code's direct access faulted
// (Dynarmic then recompiles the block to call these), so they check what
// the guest may touch and turn the rest into a precise SIGSEGV.

void Env::fault(uint32_t addr, bool write) {
    bool mapped;
    {
        std::lock_guard g(space.lock);
        auto it = space.regions.upper_bound(addr);
        mapped = it != space.regions.begin() && addr < std::prev(it)->second.end;
    }
    t->fault_sig = SIGSEGV;
    t->fault_code = mapped ? 2 /* SEGV_ACCERR */ : 1 /* SEGV_MAPERR */;
    t->fault_addr = addr;
    t->fault_write = write;
    t->jit->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
}

template<typename T> T Env::load(uint32_t a) {
    if (!space.allows(a, sizeof(T), PROT_READ)) {
        fault(a, false);
        return 0;
    }
    T v;
    memcpy(&v, g2h(a), sizeof v);
    return v;
}
template<typename T> void Env::store(uint32_t a, T v) {
    if (!space.allows(a, sizeof(T), PROT_WRITE)) {
        fault(a, true);
        return;
    }
    code_write(a, sizeof v);  // a page code was translated from (card Y10)
    memcpy(g2h(a), &v, sizeof v);
}
template<typename T> bool Env::cas(uint32_t a, T v, T expected) {
    if (!space.allows(a, sizeof(T), PROT_WRITE)) {
        fault(a, true);
        return false;
    }
    if (a % sizeof(T)) {  // as the CPU: exclusives must be aligned
        fault(a, true);
        t->fault_sig = SIGBUS;
        t->fault_code = 1;  // BUS_ADRALN
        return false;
    }
    code_write(a, sizeof v);
    return __atomic_compare_exchange_n(reinterpret_cast<T*>(g2h(a)), &expected, v, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
}

// ---------------------------------------------------------------------------
// Measuring translation (container file `a32-stats`): Dynarmic reads each
// instruction it translates through MemoryReadCode, so counting those reads
// counts translated instructions. Per thread: those translated for the
// first time in the process, those another thread had translated (what one
// code cache per process would save) and the thread's own repeats (after
// an invalidation or a full code cache). A fork keeps the counts and the
// bitmaps, as it keeps the translations.

namespace {

std::atomic<int> stats_state{0};  // 0 not known yet, 1 on, 2 off
uint8_t* proc_seen = nullptr;
std::mutex proc_seen_lock;

// One bit per halfword of the 32-bit address space: 256 MB reserved, pages
// only where code was translated.
uint8_t* new_bitmap() {
    void* p = mmap(nullptr, size_t{1} << 28, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1,
                   0);
    return p == MAP_FAILED ? nullptr : static_cast<uint8_t*>(p);
}

void stats_code_read(Thread* t, uint32_t a) {
    int s = stats_state.load(std::memory_order_relaxed);
    if (s == 0) {
        if (!log_init()) return;  // the process state is not mapped yet
        s = stats_on ? 1 : 2;
        stats_state.store(s);
    }
    if (s != 1) return;
    if (!proc_seen) {
        std::lock_guard g(proc_seen_lock);
        if (!proc_seen) proc_seen = new_bitmap();
    }
    if (!t->seen) t->seen = new_bitmap();
    if (!proc_seen || !t->seen) return;
    uint32_t i = a >> 1;
    uint8_t bit = uint8_t(1u << (i & 7));
    uint8_t& mine = t->seen[i >> 3];
    uint8_t any = __atomic_fetch_or(&proc_seen[i >> 3], bit, __ATOMIC_RELAXED);
    if (mine & bit)
        t->st_self++;
    else if (any & bit)
        t->st_other++;
    else
        t->st_new++;
    mine |= bit;
}

}  // namespace

void stats_log(Thread* t, const char* why) {
    if (stats_state.load() != 1) return;
    char comm[32] = "?";
    char path[64];
    snprintf(path, sizeof path, "/proc/self/task/%d/comm", t->tid);
    long fd = raw(__NR_openat, AT_FDCWD, reinterpret_cast<long>(path), O_RDONLY | O_CLOEXEC);
    if (fd >= 0) {
        long n = raw(__NR_read, fd, reinterpret_cast<long>(comm), sizeof comm - 1);
        raw(__NR_close, fd);
        comm[n > 0 ? n : 0] = 0;
        if (char* nl = strchr(comm, '\n')) *nl = 0;
    }
    logf("stats %s pid %d tid %d %s: translated new %llu, other threads' %llu, own again %llu\n", why,
         static_cast<int>(raw(__NR_getpid)), t->tid, comm, static_cast<unsigned long long>(t->st_new),
         static_cast<unsigned long long>(t->st_other), static_cast<unsigned long long>(t->st_self));
}

// Every thread's counts (the SIGURG handler; skipped if the list is busy).
void stats_log_all() {
    if (!proc().lock.try_lock()) return;
    for (Thread* o : proc().threads) stats_log(o, "now");
    proc().lock.unlock();
}

std::optional<uint32_t> Env::MemoryReadCode(uint32_t a) {
    // As the kernel: code runs only from executable pages. So only those
    // hold translated code, and only changes to them invalidate it (card Y9).
    if (!space.fetch(a)) return std::nullopt;
    if (stats_state.load(std::memory_order_relaxed) != 2) stats_code_read(t, a);
    if ((a & (PAGE - 1)) > PAGE - 4 && !space.fetch(a + 3)) {
        // The word ends on the next page: its first half may still be a
        // whole 16-bit Thumb instruction.
        uint16_t lo;
        memcpy(&lo, g2h(a), 2);
        return lo;
    }
    uint32_t w = rd<uint32_t>(a);
    if (auto q = quirk_code(a, w)) return *q;
    return w;
}
uint8_t Env::MemoryRead8(uint32_t a) { return load<uint8_t>(a); }
uint16_t Env::MemoryRead16(uint32_t a) { return load<uint16_t>(a); }
uint32_t Env::MemoryRead32(uint32_t a) { return load<uint32_t>(a); }
uint64_t Env::MemoryRead64(uint32_t a) { return load<uint64_t>(a); }
void Env::MemoryWrite8(uint32_t a, uint8_t v) { store(a, v); }
void Env::MemoryWrite16(uint32_t a, uint16_t v) { store(a, v); }
void Env::MemoryWrite32(uint32_t a, uint32_t v) { store(a, v); }
void Env::MemoryWrite64(uint32_t a, uint64_t v) { store(a, v); }
bool Env::MemoryWriteExclusive8(uint32_t a, uint8_t v, uint8_t e) { return cas(a, v, e); }
bool Env::MemoryWriteExclusive16(uint32_t a, uint16_t v, uint16_t e) { return cas(a, v, e); }
bool Env::MemoryWriteExclusive32(uint32_t a, uint32_t v, uint32_t e) { return cas(a, v, e); }
bool Env::MemoryWriteExclusive64(uint32_t a, uint64_t v, uint64_t e) { return cas(a, v, e); }

void Env::InterpreterFallback(uint32_t pc, size_t n) {
    logf("no translation for %zu instruction(s) at %#x\n", n, pc);
    t->fault_sig = SIGILL;
    t->fault_code = 1;  // ILL_ILLOPC
    t->fault_addr = pc;
    t->fault_pc = pc;
    t->fault_pc_valid = true;
    t->jit->HaltExecution(HALT_FAULT);
}

void Env::CallSVC(uint32_t s) {
    swi = s;
    // Card Y9: most calls are made here, inside the JIT's callback, which
    // saves leaving Run() and finding the block again (about half of what a
    // syscall cost). The guest's registers are the JIT's state here, and the
    // next block is looked up from them, so calls that change them (a
    // restart, the shim's SIGSYS) work too. The run loop takes the calls
    // that end or replace this thread's context, and any call made while a
    // signal waits, which it delivers first.
    uint32_t nr = t->jit->Regs()[7];
    bool outer = nr == 1 || nr == 248 || nr == 11 || nr == 120 || nr == 2 || nr == 190 || nr == 119 || nr == 173 ||
                 nr == 387;  // exit, exit_group, execve, clone, fork, vfork, sigreturn, rt_sigreturn, execveat
    if (ahead_recording.load(std::memory_order_relaxed)) ahead_check();
    // Zygote translates ahead outside Run(), before it waits (ahead.cpp).
    if (is_zygote && ahead_wanted(t)) outer = true;
    // A thread naming itself may take a spare (ahead.cpp), outside Run().
    if (nr == 172 && t->jit->Regs()[0] == 15 /* PR_SET_NAME */) {
        if (t->rec_named == UINT32_MAX) t->rec_named = t->rec_n.load(std::memory_order_relaxed);
        if (ahead_spares_left()) outer = true;
    }
    if (outer || t->fault_sig || t->pending.load(std::memory_order_relaxed) || t->has_deferred) {
        t->jit->HaltExecution(HALT_SVC);
        return;
    }
    do_syscall(t);
    if (t->fault_sig || t->pending.load(std::memory_order_relaxed) || t->has_deferred)
        t->jit->HaltExecution(HALT_SIGNAL);
}

void Env::ExceptionRaised(uint32_t pc, Dynarmic::A32::Exception e) {
    using E = Dynarmic::A32::Exception;
    switch (e) {
    case E::Breakpoint:
        t->fault_sig = SIGTRAP;
        t->fault_code = 1;  // TRAP_BRKPT
        break;
    case E::NoExecuteFault: {
        bool mapped;
        {
            std::lock_guard g(space.lock);
            auto it = space.regions.upper_bound(pc);
            mapped = it != space.regions.begin() && pc < std::prev(it)->second.end;
        }
        t->fault_sig = SIGSEGV;
        t->fault_code = mapped ? 2 /* SEGV_ACCERR */ : 1 /* SEGV_MAPERR */;
        // Dynarmic keeps the block that raised this: drop it, or the page
        // would still fault once made executable (only changes to pages
        // that were executable invalidate code).
        invalidate_all(pc & ~(PAGE - 1), PAGE);
        break;
    }
    case E::UndefinedInstruction:
    case E::UnpredictableInstruction:
    case E::DecodeError:
        t->fault_sig = SIGILL;
        t->fault_code = 1;  // ILL_ILLOPC
        break;
    default:
        return;  // hints (yield, wfe, sev, preload): nothing to do
    }
    t->fault_addr = pc;
    t->fault_pc = pc;
    t->fault_pc_valid = true;
    t->jit->HaltExecution(HALT_FAULT);
}

// ---------------------------------------------------------------------------

namespace {

Thread* make_thread() {
    auto* t = new Thread;
    t->env.t = t;
    t->cp15 = std::make_shared<Cp15>();
    {
        std::lock_guard g(proc().lock);
        if (proc().free_cpus.empty()) die("more than %zu threads", MAX_THREADS);
        t->cpu = proc().free_cpus.back();
        proc().free_cpus.pop_back();
    }
    Dynarmic::A32::UserConfig cfg;
    cfg.callbacks = &t->env;
    cfg.processor_id = t->cpu;
    cfg.global_monitor = &proc().monitor;
    cfg.fastmem_pointer = ARENA;
    cfg.fastmem_exclusive_access = true;
    cfg.coprocessors[15] = t->cp15;
    cfg.enable_cycle_counting = false;
    cfg.check_halt_on_memory_access = true;  // precise faults (spec 3.5)
    // Only what is used costs memory; a cold app start ran 13% faster than
    // with 32 MB (zygote keeps more of what its preloading translated), for
    // 26 MB more in zygote (card Y9, spec section 9).
    cfg.code_cache_size = 128u << 20;
    static std::once_flag once;
    std::call_once(once, [&] {
        if (getenv("NB_A32_PRIVATE")) return;
        static SharedEnv* env = new SharedEnv;
        Dynarmic::A32::UserConfig all = cfg;
        all.callbacks = env;
        shared_code = Dynarmic::A32::MakeSharedCode(all);
    });
    cfg.shared_code = shared_code;
    t->jit = std::make_unique<Dynarmic::A32::Jit>(cfg);
    return t;
}

}  // namespace

Thread* new_spare_thread() { return make_thread(); }

Thread* new_thread(const std::array<uint32_t, 16>& regs, uint32_t cpsr, const Thread* parent) {
    // A start spare first (a zygote child's: every thread's start code),
    // then an idle thread's Jit (zygote's daemons, apps' thread pools).
    Thread* t = parent ? ahead_start_spare() : nullptr;
    if (!t && parent) {
        std::lock_guard g(proc().lock);
        if (!proc().idle.empty()) {
            t = proc().idle.back();
            proc().idle.pop_back();
        }
    }
    if (!t) t = make_thread();
    t->jit->Regs() = regs;
    t->jit->SetCpsr(cpsr);
    if (parent) {
        t->jit->ExtRegs() = parent->jit->ExtRegs();
        t->jit->SetFpscr(parent->jit->Fpscr());
        t->tpidruro() = parent->tpidruro();
        t->tpidrurw() = parent->tpidrurw();
        t->mask = parent->mask;
    }
    std::lock_guard g(proc().lock);
    proc().threads.push_back(t);
    return t;
}

// A thread that exited, or whose thread took a spare, made ready to be a
// new one (new_thread sets the rest); its Jit keeps its code. It left its
// last Run() through the run loop (exit is an outer call), so the Jit is
// not running.
static void recycle(Thread* t) {
    t->tid = 0;
    t->host = {};
    t->joinable = false;
    t->rec_n.store(0, std::memory_order_relaxed);
    t->rec_named = UINT32_MAX;
    t->clear_tid = 0;
    t->robust_list = 0;
    t->mask = 0;
    t->altstack = GuestAltStack{};
    t->pending.store(0);
    t->has_deferred = false;
    t->q_head.store(0);
    t->q_tail.store(0);
    t->fault_sig = t->fault_code = 0;
    t->fault_addr = t->fault_pc = 0;
    t->fault_pc_valid = t->fault_write = false;
    t->jit->ClearHalt(static_cast<Dynarmic::HaltReason>(~0u));
    t->jit->ClearExclusiveState();
}

Thread* adopt_spare(Thread* old, Thread* s) {
    // The swap is atomic for every other user of a Thread: they find
    // threads under the process lock, and this thread's own host signal
    // handler uses `self`, so host signals wait until it is done.
    sigset_t all, prev;
    sigfillset(&all);
    pthread_sigmask(SIG_SETMASK, &all, &prev);
    {
        std::lock_guard g(proc().lock);
        s->jit->Regs() = old->jit->Regs();
        s->jit->ExtRegs() = old->jit->ExtRegs();
        s->jit->SetCpsr(old->jit->Cpsr());
        s->jit->SetFpscr(old->jit->Fpscr());
        s->tid = old->tid;
        s->host = old->host;
        s->joinable = old->joinable;
        s->seen = old->seen;
        s->st_new = old->st_new, s->st_other = old->st_other, s->st_self = old->st_self;
        s->rec = old->rec;
        old->rec = nullptr;
        s->rec_n.store(old->rec_n.load(std::memory_order_relaxed), std::memory_order_relaxed);
        s->rec_named = old->rec_named;
        s->tpidruro() = old->tpidruro(), s->tpidrurw() = old->tpidrurw();
        s->clear_tid = old->clear_tid;
        s->robust_list = old->robust_list;
        s->mask = old->mask;
        s->altstack = old->altstack;
        s->has_deferred = old->has_deferred;
        memcpy(s->queue, old->queue, sizeof s->queue);
        s->q_head.store(old->q_head.load());
        s->q_tail.store(old->q_tail.load());
        s->pending.store(old->pending.load());
        s->fault_sig = old->fault_sig, s->fault_code = old->fault_code;
        s->fault_addr = old->fault_addr, s->fault_pc = old->fault_pc;
        s->fault_pc_valid = old->fault_pc_valid, s->fault_write = old->fault_write;
        memcpy(s->faulted, old->faulted, sizeof s->faulted);
        s->n_faulted.store(old->n_faulted.load());
        {
            std::lock_guard a(old->inval_lock);
            std::lock_guard b(s->inval_lock);
            s->inval.insert(s->inval.end(), old->inval.begin(), old->inval.end());
        }
        std::replace(proc().threads.begin(), proc().threads.end(), old, s);
        self = s;
        // The old Jit has the threads' start code: kept for the next new
        // thread. It runs nothing, as this thread is in its run loop. What
        // it has to invalidate stays queued.
        if (proc().idle.size() < IDLE_MAX) {
            old->seen = nullptr;
            recycle(old);
            proc().idle.push_back(old);
            old = nullptr;
        } else {
            proc().free_cpus.push_back(old->cpu);
        }
    }
    pthread_sigmask(SIG_SETMASK, &prev, nullptr);
    // Ranges zygote invalidated after it translated into the spare, and
    // those queued for the old Jit.
    apply_invalidations(s);
    delete old;
    return s;
}

std::atomic<bool> sample_request{false};

void take_sample(Thread* t) {
    if (sample_request.exchange(false)) {
        std::lock_guard g(proc().lock);
        for (Thread* o : proc().threads)
            if (o != t && o->jit) o->jit->HaltExecution(HALT_SAMPLE);
    }
    stats_log(t, "sample");
    auto& r = t->jit->Regs();
    logf("sample tid %d pc %08x%s lr %08x sp %08x r0 %08x r1 %08x r2 %08x r3 %08x\n", t->tid, r[15],
         (t->jit->Cpsr() & 0x20) ? " thumb" : "", r[14], r[13], r[0], r[1], r[2], r[3]);
}

[[noreturn]] void run(Thread* t) {
    self = t;
    using Dynarmic::Has;
    for (;;) {
        if (t->fault_sig || t->pending.load(std::memory_order_relaxed) || t->has_deferred) deliver_pending();
        Dynarmic::HaltReason hr = t->jit->Run();
        if (Has(hr, Dynarmic::HaltReason::MemoryAbort)) t->jit->ClearHalt(Dynarmic::HaltReason::MemoryAbort);
        if (Has(hr, HALT_FAULT)) t->jit->ClearHalt(HALT_FAULT);
        if (Has(hr, HALT_SIGNAL)) t->jit->ClearHalt(HALT_SIGNAL);
        if (Has(hr, HALT_INVAL)) t->jit->ClearHalt(HALT_INVAL);
        if (Has(hr, HALT_SAMPLE)) {
            t->jit->ClearHalt(HALT_SAMPLE);
            take_sample(t);
        }
        flush_code_faults(t);
        apply_invalidations(t);
        if (Has(hr, HALT_SVC)) {
            t->jit->ClearHalt(HALT_SVC);
            if (is_zygote && !t->fault_sig) ahead_idle(t);
            bool naming = t->jit->Regs()[7] == 172 && t->jit->Regs()[0] == 15;  // prctl(PR_SET_NAME)
            if (!t->fault_sig) do_syscall(t);
            if (naming) t = ahead_named(t);
        }
    }
}

// ---------------------------------------------------------------------------
// The robust futex list (kernel/futex/core.c, exit_robust_list), in the
// guest's 32-bit layout: { next, futex_offset, list_op_pending }.

namespace {

void wake_robust(uint32_t futex, int tid) {
    if (!space.allows(futex, 4, PROT_READ | PROT_WRITE)) return;
    auto* p = static_cast<uint32_t*>(g2h(futex));
    uint32_t v = __atomic_load_n(p, __ATOMIC_SEQ_CST);
    for (;;) {
        if ((v & FUTEX_TID_MASK) != uint32_t(tid)) return;
        uint32_t nv = (v & FUTEX_WAITERS) | FUTEX_OWNER_DIED;
        if (__atomic_compare_exchange_n(p, &v, nv, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST)) break;
    }
    if (v & FUTEX_WAITERS) raw(__NR_futex, reinterpret_cast<long>(p), FUTEX_WAKE, 1);
}

void exit_robust_list(Thread* t) {
    uint32_t head = t->robust_list;
    if (!head || !space.allows(head, 12, PROT_READ)) return;
    int32_t off = rd<int32_t>(head + 4);
    uint32_t pending = rd<uint32_t>(head + 8);
    uint32_t entry = rd<uint32_t>(head);
    for (int n = 0; entry != head && n < 2048; n++) {
        uint32_t next = space.allows(entry & ~1u, 4, PROT_READ) ? rd<uint32_t>(entry & ~1u) : head;
        if (entry != pending) wake_robust((entry & ~1u) + off, t->tid);
        entry = next;
    }
    if (pending) wake_robust((pending & ~1u) + off, t->tid);
}

}  // namespace

[[noreturn]] void thread_exit(int code) {
    Thread* t = self;
    stats_log(t, "exit");
    ahead_thread_exit(t);
    exit_robust_list(t);
    {
        std::lock_guard g(proc().lock);
        auto& v = proc().threads;
        v.erase(std::remove(v.begin(), v.end(), t), v.end());
        bool last = v.empty();
        if (last) raw(__NR_exit_group, code);
        // Freed by reap_threads once the host thread is gone (its cpu id
        // too, so that no live Jit shares it).
        if (t->joinable) proc().exited.push_back(t);
    }
    if (t->clear_tid && space.allows(t->clear_tid, 4, PROT_WRITE)) {
        __atomic_store_n(static_cast<uint32_t*>(g2h(t->clear_tid)), 0, __ATOMIC_SEQ_CST);
        raw(__NR_futex, hp(t->clear_tid), FUTEX_WAKE, 1);
    }
    // The Jit stays alive until reap_threads: this host thread is still
    // inside code that belongs to it until pthread_exit.
    pthread_exit(nullptr);
}

namespace {

// Frees the Jits of exited threads (each holds a 32 MB code cache), or
// keeps them for new threads (Process::idle): joins their host threads,
// which are past their guest code by then.
void reap_threads() {
    std::vector<Thread*> gone;
    {
        std::lock_guard g(proc().lock);
        gone.swap(proc().exited);
    }
    for (Thread* t : gone) {
        pthread_join(t->host, nullptr);
        ahead_free(t);
        {
            std::lock_guard g(proc().lock);
            if (!shared_code && proc().idle.size() < IDLE_MAX) {
                recycle(t);
                proc().idle.push_back(t);
                continue;
            }
        }
        size_t cpu = t->cpu;
        delete t;
        std::lock_guard g(proc().lock);
        proc().free_cpus.push_back(cpu);
    }
}

}  // namespace

namespace {

struct Start {
    Thread* t;
    uint32_t flags, ptid, ctid;
    sem_t ready;
};

void* thread_main(void* arg) {
    auto* s = static_cast<Start*>(arg);
    Thread* t = s->t;
    self = t;
    t->tid = static_cast<int>(raw(__NR_gettid));
    t->host = pthread_self();
    t->joinable = true;
    if (s->flags & CLONE_PARENT_SETTID) wr<uint32_t>(s->ptid, t->tid);
    if (s->flags & CLONE_CHILD_SETTID) wr<uint32_t>(s->ctid, t->tid);
    if (s->flags & CLONE_CHILD_CLEARTID) t->clear_tid = s->ctid;
    apply_mask(t->mask);
    sem_post(&s->ready);
    // A start spare: what zygote and this process invalidated since it was
    // translated into.
    apply_invalidations(t);
    run(t);
}

}  // namespace

long sys_clone(uint32_t flags, uint32_t stack, uint32_t ptid, uint32_t tls, uint32_t ctid) {
    Thread* parent = self;
    if (!(flags & CLONE_VM) || (flags & CLONE_VFORK)) {
        long pid = sys_fork(flags & CLONE_VFORK);
        if (pid == 0) {
            if (stack) parent->jit->Regs()[13] = stack;
            if (flags & CLONE_SETTLS) parent->tpidruro() = tls;
            if (flags & CLONE_CHILD_SETTID) wr<uint32_t>(ctid, parent->tid);
            if (flags & CLONE_CHILD_CLEARTID) parent->clear_tid = ctid;
        } else if (pid > 0 && (flags & CLONE_PARENT_SETTID)) {
            wr<uint32_t>(ptid, pid);
        }
        return pid;
    }
    reap_threads();
    auto regs = parent->jit->Regs();
    regs[0] = 0;
    if (stack) regs[13] = stack;
    Thread* t = new_thread(regs, parent->jit->Cpsr(), parent);
    if (flags & CLONE_SETTLS) t->tpidruro() = tls;
    // A new thread does not inherit the alternate signal stack.
    t->altstack = GuestAltStack{};
    Start s{t, flags, ptid, ctid, {}};
    sem_init(&s.ready, 0, 0);
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 1u << 20);
    pthread_t th;
    int err = pthread_create(&th, &attr, thread_main, &s);
    pthread_attr_destroy(&attr);
    if (err) {
        std::lock_guard g(proc().lock);
        auto& v = proc().threads;
        v.erase(std::remove(v.begin(), v.end(), t), v.end());
        proc().free_cpus.push_back(t->cpu);
        return -err;
    }
    while (sem_wait(&s.ready) != 0) {
    }
    sem_destroy(&s.ready);
    return t->tid;
}

long sys_fork(bool /*vfork: runs as fork, as in the shim*/) {
    // Zygote has just stopped its daemon threads: their Jits become idle
    // ones, which the child's threads and zygote's own take.
    reap_threads();
    // Hold nb-a32's locks across fork so that the child finds none taken by
    // a thread it does not have.
    process_lock();
    space.lock.lock();
    if (shared_code) LockSharedCode(*shared_code);
    pid_t pid = fork();
    if (shared_code) {
        if (pid == 0) SharedCodeForked(*shared_code, self->jit.get());
        else UnlockSharedCode(*shared_code);
    }
    space.lock.unlock();
    process_unlock();
    if (pid < 0) return -errno;
    if (pid == 0) {
        Thread* t = self;
        t->tid = static_cast<int>(raw(__NR_gettid));
        std::lock_guard g(proc().lock);
        proc().threads.assign(1, t);
        // The other threads do not exist here: their Jits are dropped
        // unfreed (their memory is this process's copy, and small).
        proc().exited.clear();
        proc().free_cpus.clear();
        for (size_t i = MAX_THREADS; i-- > 0;) {
            bool idle = std::any_of(proc().idle.begin(), proc().idle.end(), [i](Thread* o) { return o->cpu == i; });
            if (i != t->cpu && !idle && !ahead_cpu_reserved(i)) proc().free_cpus.push_back(i);
        }
    }
    if (pid == 0 && is_zygote) ahead_fork_child();
    return pid;
}

// ---------------------------------------------------------------------------
// execve: the shim chooses what to run (its exec rules pick nb-a32 for
// 32-bit programs on translating hosts). When the next program is nb-a32
// again, it gets the guest's filter in a memfd (spec section 3.1). With
// --root (tests, no shim), a 32-bit program is started under nb-a32 here.

namespace {

std::vector<std::string> guest_strings(uint32_t arr) {
    std::vector<std::string> v;
    for (uint32_t i = 0; arr; i++) {
        uint32_t p = rd<uint32_t>(arr + 4 * i);
        if (!p) break;
        v.emplace_back(static_cast<const char*>(g2h(p)));
    }
    return v;
}

bool is_elf32(const std::string& path) {
    int fd = open(path.c_str(), O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    unsigned char h[5] = {};
    bool r = read(fd, h, 5) == 5 && memcmp(h, ELFMAG, SELFMAG) == 0 && h[EI_CLASS] == ELFCLASS32;
    close(fd);
    return r;
}

}  // namespace

long sys_execve(uint32_t path, uint32_t argv, uint32_t envp) {
    std::string p = host_path(path);
    std::vector<std::string> args = guest_strings(argv), env = guest_strings(envp);
    char real[4096];
    bool to_self = realpath(p.c_str(), real) && self_exe == real;
    std::vector<std::string> host_args;
    int filter_fd = -1;
    if (!to_self && is_elf32(p)) {
        // A 32-bit program directly (tests, no shim; in a container the
        // shim's exec rules choose nb-a32 themselves): run it under nb-a32.
        host_args = {self_exe};
        if (!root.empty()) {
            host_args.push_back("--root");
            host_args.push_back(root);
        }
        if (root_owner) host_args.push_back("--root-owner");
        filter_fd = filter_fd_for_exec();
        if (filter_fd >= 0) {
            host_args.push_back("--filter");
            host_args.push_back(std::to_string(filter_fd));
        }
        host_args.push_back("--exe");
        host_args.push_back(static_cast<const char*>(g2h(path)));
        host_args.insert(host_args.end(), args.begin(), args.end());
        p = self_exe;
    } else if (to_self) {
        filter_fd = filter_fd_for_exec();
        host_args.push_back(args.empty() ? self_exe : args[0]);
        if (filter_fd >= 0) {
            host_args.push_back("--filter");
            host_args.push_back(std::to_string(filter_fd));
        }
        host_args.insert(host_args.end(), args.begin() + (args.empty() ? 0 : 1), args.end());
    } else {
        host_args = args;
    }
    std::vector<char*> av, ev;
    for (auto& s : host_args) av.push_back(s.data());
    av.push_back(nullptr);
    for (auto& s : env) ev.push_back(s.data());
    ev.push_back(nullptr);
    long r = raw(__NR_execve, reinterpret_cast<long>(p.c_str()), reinterpret_cast<long>(av.data()),
                 reinterpret_cast<long>(ev.data()));
    if (filter_fd >= 0) close(filter_fd);
    return r;
}

}  // namespace a32
