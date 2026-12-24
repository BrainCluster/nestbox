// Guest signals (spec section 3.5).
//
// The guest's dispositions and blocked mask are mirrored onto the host:
// a guest SIG_DFL or SIG_IGN is the host's too, and a signal the guest
// blocks is blocked on the host thread. The kernel then queues, ignores and
// applies default actions exactly as for a native process, and sigwait or
// signalfd work as they are. A signal the guest handles reaches on_host
// below, which queues it for the thread and stops its translated code;
// the thread then builds an arm32 signal frame and runs the guest handler.
//
// Synchronous signals (SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGTRAP) stay with
// nb-a32 and Dynarmic on the host: the guest's own faults are found by the
// memory callbacks and Dynarmic's exceptions, not by host signals.
#include "a32.h"

#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <ucontext.h>
#include <unistd.h>

extern "C" {
long nb_safe_syscall(long nr, long a, long b, long c, long d, long e, long f, const std::atomic<uint32_t>* pending);
extern char nb_safe_start[], nb_safe_end[], nb_safe_eintr[];
void nb_a32_restorer();
}

// long nb_safe_syscall(nr, a..f, pending): makes the call unless *pending is
// set. A signal that arrives between the check and the svc moves the pc to
// nb_safe_eintr (on_host), so it is never lost while the call blocks.
asm(R"(
    .text
    .globl nb_safe_syscall
    .type nb_safe_syscall, %function
nb_safe_syscall:
    mov x8, x0
    mov x0, x1
    mov x1, x2
    mov x2, x3
    mov x3, x4
    mov x4, x5
    mov x5, x6
    .globl nb_safe_start
nb_safe_start:
    ldr w9, [x7]
    cbnz w9, nb_safe_eintr
    svc #0
    .globl nb_safe_end
nb_safe_end:
    ret
    .globl nb_safe_eintr
nb_safe_eintr:
    mov x0, #-4
    ret
)");

namespace a32 {

namespace {

constexpr int NSIG_GUEST = 64;
std::mutex actions_lock;
GuestSigaction actions[NSIG_GUEST + 1];

inline uint64_t bit(int sig) { return 1ULL << (sig - 1); }
constexpr uint64_t UNBLOCKABLE = (1ULL << (SIGKILL - 1)) | (1ULL << (SIGSTOP - 1));
constexpr uint64_t SYNC = (1ULL << (SIGSEGV - 1)) | (1ULL << (SIGBUS - 1)) | (1ULL << (SIGILL - 1)) |
                          (1ULL << (SIGFPE - 1)) | (1ULL << (SIGTRAP - 1));

bool is_sync(int sig) { return sig > 0 && (SYNC & bit(sig)); }

// Default action ignores these (signal(7)).
bool default_ignores(int sig) {
    return sig == SIGCHLD || sig == SIGURG || sig == SIGWINCH || sig == SIGCONT;
}

struct KSigaction {
    uint64_t handler, flags, restorer, mask;
};
constexpr uint64_t K_SA_RESTORER = 0x04000000;

void host_action(int sig, uint64_t handler, uint64_t flags) {
    KSigaction k{handler, flags, 0, 0};
    if (handler > 1) {
        k.flags |= SA_SIGINFO | SA_ONSTACK | K_SA_RESTORER;
        k.restorer = reinterpret_cast<uint64_t>(&nb_a32_restorer);
        k.mask = ~0ULL & ~SYNC;  // nothing else while the handler queues
    }
    raw(__NR_rt_sigaction, sig, reinterpret_cast<long>(&k), 0, 8);
}

void on_host(int sig, siginfo_t* info, void* ucv);

// Makes the host disposition follow the guest's (callers hold actions_lock).
void mirror(int sig) {
    if (sig == SIGKILL || sig == SIGSTOP || is_sync(sig)) return;
    const GuestSigaction& a = actions[sig];
    // SIGCHLD's flags change what the kernel does for children.
    uint64_t keep = a.flags & (SA_NOCLDSTOP | SA_NOCLDWAIT);
    if (a.handler == 0) host_action(sig, 0, keep);
    else if (a.handler == 1) host_action(sig, 1, keep);
    else host_action(sig, reinterpret_cast<uint64_t>(&on_host), keep);
}

[[noreturn]] void terminate_with(int sig) {
    host_action(sig, 0, 0);
    sigset_t s;
    sigemptyset(&s);
    sigaddset(&s, sig);
    raw(__NR_rt_sigprocmask, SIG_UNBLOCK, reinterpret_cast<long>(&s), 0, 8);
    raw(__NR_tgkill, raw(__NR_getpid), raw(__NR_gettid), sig);
    for (;;) pause();
}

void on_host(int sig, siginfo_t* info, void* ucv) {
    Thread* t = self;
    auto* uc = static_cast<ucontext_t*>(ucv);
    // nb-a32 writing into a code page it protected (card Y10): unprotected
    // now, the write is made again on return.
    if (sig == SIGSEGV && info->si_code == SEGV_ACCERR && code_fault(reinterpret_cast<uint64_t>(info->si_addr)))
        return;
    // One that was sent (raise, or a crash handler passing its signal on)
    // goes to the guest like any other.
    if (!t || (is_sync(sig) && info->si_code > 0)) {
        // A fault in nb-a32 itself (Dynarmic passes on what is not its own).
        // Into the container's log too (a32.log): stderr is often nowhere.
        // Not signal-safe, but the process ends here anyway.
        // nb-a32 is static at a fixed address: addr2line takes these as they are.
        logf("host signal %d at pc %#llx, addr %p, lr %#llx\n", sig,
             static_cast<unsigned long long>(uc->uc_mcontext.pc), info->si_addr,
             static_cast<unsigned long long>(uc->uc_mcontext.regs[30]));
        terminate_with(sig);
    }
    uint32_t tail = t->q_tail.load(std::memory_order_relaxed);
    if (tail - t->q_head.load(std::memory_order_acquire) < Thread::QUEUE) {
        host_siginfo_to_guest(*info, t->queue[tail % Thread::QUEUE]);
        t->q_tail.store(tail + 1, std::memory_order_release);
    }
    t->pending.store(1, std::memory_order_release);
    if (t->jit) t->jit->HaltExecution(HALT_SIGNAL);
    // About to block in a call that would not see the signal: return
    // -EINTR from it instead.
    uint64_t pc = uc->uc_mcontext.pc;
    if (pc >= reinterpret_cast<uint64_t>(nb_safe_start) && pc < reinterpret_cast<uint64_t>(nb_safe_end))
        uc->uc_mcontext.pc = reinterpret_cast<uint64_t>(nb_safe_eintr);
}

// Moves what the host handler queued into the thread's own list.
thread_local std::vector<SigInfo32> deferred;

void drain(Thread* t) {
    t->pending.store(0, std::memory_order_relaxed);
    uint32_t head = t->q_head.load(std::memory_order_relaxed);
    uint32_t tail = t->q_tail.load(std::memory_order_acquire);
    for (; head != tail; head++) deferred.push_back(t->queue[head % Thread::QUEUE]);
    t->q_head.store(head, std::memory_order_release);
    t->has_deferred = !deferred.empty();
}

inline int sig_of(const SigInfo32& i) {
    int s;
    memcpy(&s, i.b, 4);
    return s;
}

// ---------------------------------------------------------------------------
// Frames (arch/arm/kernel/signal.c): struct rt_sigframe { siginfo; ucontext },
// struct sigframe { ucontext }. ucontext: flags, link, stack (12), sigcontext
// (21 words), sigmask (8, padded to 128), regspace (512: the VFP block).

constexpr uint32_t UC_STACK = 8, UC_MCONTEXT = 20, UC_SIGMASK = 104, UC_REGSPACE = 232, UC_SIZE = 744;
constexpr uint32_t MC_TRAPNO = 0, MC_ERROR = 4, MC_OLDMASK = 8, MC_R0 = 12, MC_PC = 72, MC_CPSR = 76, MC_FAULT = 80;
constexpr uint32_t VFP_MAGIC = 0x56465001, VFP_SIZE = 280;
constexpr uint32_t RT_FRAME = 128 + UC_SIZE;
constexpr uint32_t TRAMP_SIGRETURN = VECTORS + 0x500, TRAMP_RT_SIGRETURN = VECTORS + 0x50c;

bool on_altstack(const Thread* t, uint32_t sp) {
    return !(t->altstack.flags & SS_DISABLE) && sp - t->altstack.sp <= t->altstack.size;
}

void write_ucontext(Thread* t, uint32_t uc, uint64_t old_mask, int sig, const SigInfo32& info) {
    auto& R = t->jit->Regs();
    memset(g2h(uc), 0, UC_SIZE);
    wr<uint32_t>(uc + UC_STACK, t->altstack.sp);
    wr<uint32_t>(uc + UC_STACK + 4, (t->altstack.flags & SS_DISABLE) ? SS_DISABLE : (on_altstack(t, R[13]) ? SS_ONSTACK : 0));
    wr<uint32_t>(uc + UC_STACK + 8, t->altstack.size);
    uint32_t mc = uc + UC_MCONTEXT;
    if (is_sync(sig)) {
        uint32_t addr;
        memcpy(&addr, info.b + 12, 4);
        wr<uint32_t>(mc + MC_TRAPNO, sig == SIGSEGV || sig == SIGBUS ? 14 : 6);
        wr<uint32_t>(mc + MC_ERROR, t->fault_write ? 0x800 : 0);  // FSR.WnR for writes
        wr<uint32_t>(mc + MC_FAULT, addr);
    }
    wr<uint32_t>(mc + MC_OLDMASK, static_cast<uint32_t>(old_mask));
    for (int i = 0; i < 16; i++) wr<uint32_t>(mc + MC_R0 + 4 * i, R[i]);
    wr<uint32_t>(mc + MC_CPSR, t->jit->Cpsr());
    wr<uint64_t>(uc + UC_SIGMASK, old_mask);
    uint32_t vfp = uc + UC_REGSPACE;
    wr<uint32_t>(vfp, VFP_MAGIC);
    wr<uint32_t>(vfp + 4, VFP_SIZE);
    memcpy(g2h(vfp + 8), t->jit->ExtRegs().data(), 256);
    wr<uint32_t>(vfp + 264, t->jit->Fpscr());
    wr<uint32_t>(vfp + 268, 0x40000000);  // FPEXC.EN
}

void read_ucontext(Thread* t, uint32_t uc, bool rt) {
    auto& R = t->jit->Regs();
    uint32_t mc = uc + UC_MCONTEXT;
    for (int i = 0; i < 16; i++) R[i] = rd<uint32_t>(mc + MC_R0 + 4 * i);
    uint32_t cpsr = rd<uint32_t>(mc + MC_CPSR);
    // User mode only, as valid_user_regs() makes it.
    t->jit->SetCpsr((cpsr & ~0x1dfu) | 0x10);  // mode and A, I, F; T stays
    uint32_t vfp = uc + UC_REGSPACE;
    if (rd<uint32_t>(vfp) == VFP_MAGIC) {
        memcpy(t->jit->ExtRegs().data(), g2h(vfp + 8), 256);
        t->jit->SetFpscr(rd<uint32_t>(vfp + 264));
    }
    apply_mask(rd<uint64_t>(uc + UC_SIGMASK));
    if (rt) {
        // restore_altstack(): the stack_t the handler may have changed.
        uint32_t ss_sp = rd<uint32_t>(uc + UC_STACK), flags = rd<uint32_t>(uc + UC_STACK + 4),
                 size = rd<uint32_t>(uc + UC_STACK + 8);
        if (!(flags & SS_DISABLE) && size >= 2048) t->altstack = {ss_sp, 0, size};
    }
}

// A fault that kills the guest: its registers and the top of its stack in
// a32.log, enough to find the caller of a leaf like memcpy (which uses lr
// as a scratch register). The stack is read with process_vm_readv, which
// fails instead of faulting on an unmapped page.
static void log_guest_fault(Thread* t, int sig) {
    const auto& R = t->jit->Regs();
    logf("guest fault %d kills: pc %#x, addr %#x\n", sig, R[15], t->fault_addr);
    logf("  r0 %08x r1 %08x r2 %08x r3 %08x r4 %08x r5 %08x r6 %08x r7 %08x\n",
         R[0], R[1], R[2], R[3], R[4], R[5], R[6], R[7]);
    logf("  r8 %08x r9 %08x r10 %08x r11 %08x r12 %08x sp %08x lr %08x cpsr %08x\n",
         R[8], R[9], R[10], R[11], R[12], R[13], R[14], t->jit->Cpsr());
    uint32_t w[16];
    struct iovec local{w, sizeof w}, remote{g2h(R[13]), sizeof w};
    if (raw(__NR_process_vm_readv, raw(__NR_getpid), reinterpret_cast<long>(&local), 1,
            reinterpret_cast<long>(&remote), 1, 0) == static_cast<long>(sizeof w)) {
        logf("  stack %08x %08x %08x %08x %08x %08x %08x %08x\n", w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]);
        logf("        %08x %08x %08x %08x %08x %08x %08x %08x\n", w[8], w[9], w[10], w[11], w[12], w[13], w[14], w[15]);
    }
    // The instruction and the mapping it is in: which file, at which offset
    // (pc minus the mapping's start plus its file offset).
    uint32_t insn[2] = {0, 0};
    struct iovec il{insn, sizeof insn}, ir{g2h(R[15] & ~1u), sizeof insn};
    if (raw(__NR_process_vm_readv, raw(__NR_getpid), reinterpret_cast<long>(&il), 1, reinterpret_cast<long>(&ir), 1,
            0) == static_cast<long>(sizeof insn))
        logf("  at pc: %08x %08x\n", insn[0], insn[1]);
    int fd = static_cast<int>(raw(__NR_openat, AT_FDCWD, reinterpret_cast<long>("/proc/self/maps"), O_RDONLY | O_CLOEXEC));
    if (fd < 0) return;
    static char buf[1 << 16];
    size_t n = 0;
    for (long r; n < sizeof buf - 1 && (r = raw(__NR_read, fd, reinterpret_cast<long>(buf + n), sizeof buf - 1 - n)) > 0;)
        n += static_cast<size_t>(r);
    raw(__NR_close, fd);
    buf[n] = 0;
    uintptr_t want = reinterpret_cast<uintptr_t>(g2h(R[15] & ~1u));
    for (char* line = buf; line && *line;) {
        char* next = strchr(line, '\n');
        if (next) *next++ = 0;
        uintptr_t lo = 0, hi = 0;
        unsigned long long off = 0;
        if (sscanf(line, "%lx-%lx %*s %llx", &lo, &hi, &off) == 3 && want >= lo && want < hi) {
            logf("  in: %s (file offset %#llx)\n", line, off + (want - lo));
            break;
        }
        line = next;
    }
}

// Runs the guest handler for one signal on this thread.
bool setup_frame(Thread* t, int sig, const SigInfo32& info, bool forced) {
    GuestSigaction a;
    {
        std::lock_guard g(actions_lock);
        a = actions[sig];
        if (forced && (a.handler <= 1 || (t->mask & bit(sig)))) {
            // force_sig(): an ignored or blocked fault kills.
            log_guest_fault(t, sig);
            terminate_with(sig);
        }
        if (a.handler == 1) return false;
        if (a.handler == 0) {
            if (default_ignores(sig)) return false;
            if (forced) log_guest_fault(t, sig);
            terminate_with(sig);
        }
        if (a.flags & SA_RESETHAND) {
            actions[sig] = GuestSigaction{};
            mirror(sig);
        }
    }
    auto& R = t->jit->Regs();
    uint32_t sp = R[13];
    if ((a.flags & SA_ONSTACK) && !(t->altstack.flags & SS_DISABLE) && !on_altstack(t, sp))
        sp = t->altstack.sp + t->altstack.size;
    bool rt = a.flags & SA_SIGINFO;
    uint32_t size = rt ? RT_FRAME : UC_SIZE;
    sp = (sp - size) & ~7u;
    if (!space.allows(sp, size, PROT_READ | PROT_WRITE)) terminate_with(SIGSEGV);  // no room for the frame
    uint32_t uc = rt ? sp + 128 : sp;
    if (rt) memcpy(g2h(sp), info.b, 128);
    write_ucontext(t, uc, t->mask, sig, info);

    uint64_t m = t->mask | a.mask;
    if (!(a.flags & SA_NODEFER)) m |= bit(sig);
    apply_mask(m);

    R[0] = sig;
    R[1] = rt ? sp : 0;
    R[2] = rt ? uc : 0;
    R[13] = sp;
    R[14] = (a.flags & 0x04000000 /* SA_RESTORER */) && a.restorer ? a.restorer : (rt ? TRAMP_RT_SIGRETURN : TRAMP_SIGRETURN);
    R[15] = a.handler & ~1u;
    uint32_t cpsr = t->jit->Cpsr() & ~(0x20u | 0x0600fc00u);  // T and IT bits
    if (a.handler & 1) cpsr |= 0x20;
    t->jit->SetCpsr(cpsr);
    return true;
}

}  // namespace

// ---------------------------------------------------------------------------

long safe(long n, long a, long b, long c, long d, long e, long f) {
    return nb_safe_syscall(n, a, b, c, d, e, f, &self->pending);
}

uint64_t guest_mask_of(const sigset_t& s) {
    uint64_t m;
    memcpy(&m, &s, 8);
    return m;
}

sigset_t host_mask_of(uint64_t m) {
    sigset_t s;
    sigemptyset(&s);
    memcpy(&s, &m, 8);
    return s;
}

void apply_mask(uint64_t m) {
    m &= ~UNBLOCKABLE;
    self->mask = m;
    uint64_t host = m & ~SYNC;
    raw(__NR_rt_sigprocmask, SIG_SETMASK, reinterpret_cast<long>(&host), 0, 8);
}

void signals_init() {
    // What execve kept: ignored signals stay ignored, the mask stays.
    for (int sig = 1; sig <= NSIG_GUEST; sig++) {
        KSigaction k{};
        if (raw(__NR_rt_sigaction, sig, 0, reinterpret_cast<long>(&k), 8) == 0 && k.handler == 1)
            actions[sig].handler = 1;
    }
    uint64_t m = 0;
    raw(__NR_rt_sigprocmask, SIG_BLOCK, 0, reinterpret_cast<long>(&m), 8);
    self->mask = m;
}

void install_host_handlers() {
    // nb-a32's own crashes; Dynarmic chains to this for faults outside its
    // code.
    for (int sig : {SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGTRAP}) host_action(sig, reinterpret_cast<uint64_t>(&on_host), 0);
    // Debugging samples, while the guest leaves SIGURG alone (its default
    // is to ignore it): `kill -URG <pid>` logs every thread's guest pc.
    host_action(SIGURG, reinterpret_cast<uint64_t>(&on_sample), SA_RESTART);
}

void on_sample(int, siginfo_t*, void*) {
    Thread* t = self;
    // With `a32-stats`, every thread's translation counts, at once: an idle
    // app's threads would only take the sample when they next run (debug
    // only; skipped if the thread list is busy).
    if (stats_on) stats_log_all();
    sample_request.store(true);
    if (t && t->jit) t->jit->HaltExecution(HALT_SAMPLE);
}

long sys_rt_sigaction(int sig, uint32_t act, uint32_t old, uint32_t size) {
    if (size != 8) return -EINVAL;
    if (sig < 1 || sig > NSIG_GUEST) return -EINVAL;
    if (act && (sig == SIGKILL || sig == SIGSTOP)) return -EINVAL;
    std::lock_guard g(actions_lock);
    // struct sigaction (arm32 kernel): handler, flags, restorer, mask[2].
    if (old) {
        const GuestSigaction& a = actions[sig];
        wr<uint32_t>(old, a.handler);
        wr<uint32_t>(old + 4, a.flags);
        wr<uint32_t>(old + 8, a.restorer);
        wr<uint64_t>(old + 12, a.mask);
    }
    if (act) {
        GuestSigaction a{rd<uint32_t>(act), rd<uint32_t>(act + 4), rd<uint32_t>(act + 8), rd<uint64_t>(act + 12)};
        a.mask &= ~UNBLOCKABLE;
        actions[sig] = a;
        mirror(sig);
    }
    return 0;
}

long sys_sigaction_old(int sig, uint32_t act, uint32_t old) {
    // struct old_sigaction: handler, mask (32 bits), flags, restorer.
    if (sig < 1 || sig > NSIG_GUEST) return -EINVAL;
    if (act && (sig == SIGKILL || sig == SIGSTOP)) return -EINVAL;
    std::lock_guard g(actions_lock);
    if (old) {
        const GuestSigaction& a = actions[sig];
        wr<uint32_t>(old, a.handler);
        wr<uint32_t>(old + 4, static_cast<uint32_t>(a.mask));
        wr<uint32_t>(old + 8, a.flags);
        wr<uint32_t>(old + 12, a.restorer);
    }
    if (act) {
        GuestSigaction a{rd<uint32_t>(act), rd<uint32_t>(act + 8), rd<uint32_t>(act + 12), rd<uint32_t>(act + 4)};
        actions[sig] = a;
        mirror(sig);
    }
    return 0;
}

long sys_rt_sigprocmask(int how, uint32_t set, uint32_t old, uint32_t size) {
    if (size != 8) return -EINVAL;
    uint64_t cur = self->mask;
    if (set) {
        uint64_t s = rd<uint64_t>(set);
        switch (how) {
        case SIG_BLOCK: cur |= s; break;
        case SIG_UNBLOCK: cur &= ~s; break;
        case SIG_SETMASK: cur = s; break;
        default: return -EINVAL;
        }
    }
    if (old) wr<uint64_t>(old, self->mask);
    if (set) apply_mask(cur);
    return 0;
}

long sys_sigprocmask_old(int how, uint32_t set, uint32_t old) {
    uint64_t cur = self->mask;
    if (set) {
        uint64_t s = rd<uint32_t>(set);
        switch (how) {
        case SIG_BLOCK: cur |= s; break;
        case SIG_UNBLOCK: cur &= ~s; break;
        case SIG_SETMASK: cur = (cur & ~0xffffffffULL) | s; break;
        default: return -EINVAL;
        }
    }
    if (old) wr<uint32_t>(old, static_cast<uint32_t>(self->mask));
    if (set) apply_mask(cur);
    return 0;
}

long sys_sigaltstack(uint32_t ss, uint32_t old) {
    Thread* t = self;
    uint32_t sp = t->jit->Regs()[13];
    if (old) {
        wr<uint32_t>(old, t->altstack.sp);
        wr<uint32_t>(old + 4, (t->altstack.flags & SS_DISABLE) ? SS_DISABLE : (on_altstack(t, sp) ? SS_ONSTACK : 0));
        wr<uint32_t>(old + 8, t->altstack.size);
    }
    if (ss) {
        if (on_altstack(t, sp)) return -EPERM;
        uint32_t nsp = rd<uint32_t>(ss), flags = rd<uint32_t>(ss + 4), size = rd<uint32_t>(ss + 8);
        if (flags & SS_DISABLE) t->altstack = {0, SS_DISABLE, 0};
        else if (flags & ~SS_ONSTACK) return -EINVAL;
        else if (size < 2048) return -ENOMEM;
        else t->altstack = {nsp, 0, size};
    }
    return 0;
}

long sys_rt_sigsuspend(uint32_t set, uint32_t size) {
    if (size != 8) return -EINVAL;
    Thread* t = self;
    uint64_t saved = t->mask;
    apply_mask(rd<uint64_t>(set));
    uint64_t host = t->mask & ~SYNC;
    for (;;) {
        long r = safe(__NR_rt_sigsuspend, reinterpret_cast<long>(&host), 8);
        if (r != -EINTR || !interrupted_for_nothing()) break;
    }
    // The handler's frame must restore the old mask: deliver now, with the
    // temporary mask in place, then record the old one in the frame.
    // The handler's frame holds the temporary mask, which sigreturn would
    // restore: it must restore the old one (the frame is at sp; an rt
    // frame's ucontext follows its siginfo, and r2 points at it).
    if (deliver_pending()) {
        auto& R = t->jit->Regs();
        uint32_t uc = R[2] ? R[2] : R[13];
        wr<uint64_t>(uc + UC_SIGMASK, saved);
    } else {
        apply_mask(saved);
    }
    return -EINTR;
}

long sys_rt_sigtimedwait(uint32_t set, uint32_t info, uint32_t ts, uint32_t size) {
    if (size != 8) return -EINVAL;
    uint64_t s = rd<uint64_t>(set) & ~UNBLOCKABLE;
    struct timespec t, *tp = nullptr;
    if (ts) {
        t = {rd<int32_t>(ts), rd<int32_t>(ts + 4)};
        tp = &t;
    }
    // The signals waited for are blocked on the host (they are blocked in
    // the guest), so the kernel holds them for this call.
    siginfo_t hi;
    long r;
    for (;;) {
        r = safe(__NR_rt_sigtimedwait, reinterpret_cast<long>(&s), reinterpret_cast<long>(&hi),
                 reinterpret_cast<long>(tp), 8);
        if (r != -EINTR || !interrupted_for_nothing()) break;
    }
    if (r > 0 && info) {
        SigInfo32 g;
        host_siginfo_to_guest(hi, g);
        memcpy(g2h(info), g.b, 128);
    }
    return r;
}

long sys_rt_sigpending(uint32_t set, uint32_t size) {
    if (size != 8) return -EINVAL;
    uint64_t m = 0;
    raw(__NR_rt_sigpending, reinterpret_cast<long>(&m), 8);
    drain(self);
    for (auto& i : deferred) m |= bit(sig_of(i));
    wr<uint64_t>(set, m & self->mask);
    return 0;
}

void sys_rt_sigreturn() {
    Thread* t = self;
    uint32_t sp = t->jit->Regs()[13];
    read_ucontext(t, sp + 128, true);
}

void sys_sigreturn() {
    Thread* t = self;
    uint32_t sp = t->jit->Regs()[13];
    read_ucontext(t, sp, false);
}

bool interrupted_for_nothing() {
    Thread* t = self;
    drain(t);
    std::lock_guard g(actions_lock);
    for (auto& i : deferred) {
        int s = sig_of(i);
        if (s > 0 && s <= NSIG_GUEST && actions[s].handler > 1 && !(t->mask & bit(s))) return false;
    }
    return true;
}

// Whether the signal about to be delivered asks for interrupted calls to
// be made again (SA_RESTART).
bool next_signal_restarts() {
    Thread* t = self;
    drain(t);
    std::lock_guard g(actions_lock);
    for (auto& i : deferred) {
        int s = sig_of(i);
        if (s > 0 && s <= NSIG_GUEST && actions[s].handler > 1 && !(t->mask & bit(s)))
            return actions[s].flags & SA_RESTART;
    }
    return false;
}

bool deliver_pending() {
    Thread* t = self;
    if (t->fault_sig) {
        SigInfo32 info{};
        int s = t->fault_sig;
        memcpy(info.b, &s, 4);
        memcpy(info.b + 8, &t->fault_code, 4);
        memcpy(info.b + 12, &t->fault_addr, 4);
        if (t->fault_pc_valid) t->jit->Regs()[15] = t->fault_pc;
        t->fault_sig = 0;
        t->fault_pc_valid = false;
        return setup_frame(t, s, info, true);
    }
    if (t->pending.load(std::memory_order_acquire)) drain(t);
    // One signal per frame, as the kernel does per return to user mode; the
    // rest follow when the handler is entered (the loop comes back here).
    for (size_t i = 0; i < deferred.size(); i++) {
        int s = sig_of(deferred[i]);
        if (s < 1 || s > NSIG_GUEST) {
            deferred.erase(deferred.begin() + i--);
            continue;
        }
        if (t->mask & bit(s)) continue;  // stays until unblocked
        SigInfo32 info = deferred[i];
        deferred.erase(deferred.begin() + i);
        t->has_deferred = !deferred.empty();
        bool ran = setup_frame(t, s, info, false);
        if (ran) return true;
        i = size_t(-1);  // ignored: look again from the start
    }
    return false;
}

void deliver_now(const SigInfo32& info) {
    setup_frame(self, sig_of(info), info, true);
}

// ---------------------------------------------------------------------------
// siginfo: arm64's union starts at 16 and holds 64-bit pointers and longs;
// arm32's starts at 12.

void host_siginfo_to_guest(const siginfo_t& h, SigInfo32& g) {
    memset(g.b, 0, sizeof g.b);
    const uint8_t* src = reinterpret_cast<const uint8_t*>(&h);
    memcpy(g.b, src, 12);  // signo, errno, code
    const uint8_t* u = src + 16;
    uint8_t* d = g.b + 12;
    int code = h.si_code, sig = h.si_signo;
    auto put32 = [&](int off, uint32_t v) { memcpy(d + off, &v, 4); };
    auto get32 = [&](int off) { uint32_t v; memcpy(&v, u + off, 4); return v; };
    auto get64 = [&](int off) { uint64_t v; memcpy(&v, u + off, 8); return v; };
    if (code == SI_TIMER) {
        put32(0, get32(0));            // tid
        put32(4, get32(4));            // overrun
        put32(8, uint32_t(get64(8)));  // sigval
    } else if (code <= 0) {
        put32(0, get32(0));  // pid
        put32(4, get32(4));  // uid
        put32(8, uint32_t(get64(8)));
    } else if (sig == SIGCHLD) {
        put32(0, get32(0));
        put32(4, get32(4));
        put32(8, get32(8));                 // status
        put32(12, uint32_t(get64(16)));     // utime
        put32(16, uint32_t(get64(24)));     // stime
    } else if (is_sync(sig)) {
        put32(0, uint32_t(get64(0) - ARENA));  // si_addr
    } else if (sig == SIGIO) {
        put32(0, uint32_t(get64(0)));  // band
        put32(4, get32(8));            // fd
    } else if (sig == SIGSYS) {
        put32(0, uint32_t(get64(0)));
        put32(4, get32(8));
        put32(8, get32(12));
    } else {
        memcpy(d, u, 12);
    }
}

void guest_siginfo_to_host(const SigInfo32& g, siginfo_t& h) {
    memset(&h, 0, sizeof h);
    uint8_t* dst = reinterpret_cast<uint8_t*>(&h);
    memcpy(dst, g.b, 12);
    const uint8_t* s = g.b + 12;
    uint8_t* u = dst + 16;
    // si_queue and friends: pid, uid, sigval.
    memcpy(u, s, 8);
    uint32_t val;
    memcpy(&val, s + 8, 4);
    uint64_t v64 = val;
    memcpy(u + 8, &v64, 8);
}

}  // namespace a32
