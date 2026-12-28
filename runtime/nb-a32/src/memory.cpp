// The guest's address space (spec section 3.3): a 4 GiB arena whose
// offsets are guest addresses, and the guest's own view of what is mapped,
// with the protections it asked for.
#include "a32.h"

#include <algorithm>
#include <errno.h>
#include <iterator>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <unistd.h>

namespace a32 {

Space space;

void Space::remove(uint32_t start, uint32_t end) {
    auto it = regions.lower_bound(start);
    if (it != regions.begin()) --it;
    while (it != regions.end() && it->first < end) {
        uint32_t s = it->first;
        Region r = it->second;
        if (r.end <= start) {
            ++it;
            continue;
        }
        it = regions.erase(it);
        if (s < start) regions[s] = {start, r.prot};
        if (r.end > end) regions[end] = {r.end, r.prot};
    }
}

void Space::add(uint32_t start, uint32_t end, int prot) {
    remove(start, end);
    regions[start] = {end, prot};
}

void Space::protect(uint32_t start, uint32_t end, int prot) {
    // Re-add the mapped parts of [start, end) with the new protection.
    std::vector<std::pair<uint32_t, uint32_t>> parts;
    auto it = regions.lower_bound(start);
    if (it != regions.begin()) --it;
    for (; it != regions.end() && it->first < end; ++it) {
        uint32_t s = std::max(it->first, start), e = std::min(it->second.end, end);
        if (s < e) parts.push_back({s, e});
    }
    for (auto [s, e] : parts) add(s, e, prot);
}

bool Space::is_free(uint32_t start, uint32_t end) const {
    auto it = regions.lower_bound(start);
    if (it != regions.end() && it->first < end) return false;
    if (it != regions.begin()) {
        --it;
        if (it->second.end > start) return false;
    }
    return true;
}

uint32_t Space::find(uint32_t len) const {
    if (bottom_up) {
        // The lowest gap from MMAP_LEGACY_BASE up; else top-down, as the
        // kernel falls back.
        uint64_t at = MMAP_LEGACY_BASE;
        auto it = regions.upper_bound(MMAP_LEGACY_BASE);
        if (it != regions.begin()) at = std::max<uint64_t>(at, std::prev(it)->second.end);
        for (;; ++it) {
            uint64_t next = it == regions.end() ? uint64_t(MMAP_TOP) : std::min<uint64_t>(it->first, MMAP_TOP);
            if (next >= at && next - at >= len) return static_cast<uint32_t>(at);
            if (it == regions.end() || it->first >= MMAP_TOP) break;
            at = std::max<uint64_t>(at, it->second.end);
        }
    }
    uint64_t top = MMAP_TOP;
    for (auto it = regions.rbegin(); it != regions.rend(); ++it) {
        if (it->first >= top) continue;
        if (it->second.end <= top && top - it->second.end >= len) return static_cast<uint32_t>(top - len);
        top = it->first;
    }
    if (top >= uint64_t(MMAP_LOW) + len) return static_cast<uint32_t>(top - len);
    return 0;
}

bool Space::fits(uint64_t more) const {
    if (as_cur == UINT64_MAX) return true;
    uint64_t total = more;
    for (auto& [start, r] : regions) total += r.end - start;
    return total <= as_cur;
}

bool Space::any_exec(uint32_t start, uint32_t end) const {
    auto it = regions.upper_bound(start);
    if (it != regions.begin()) --it;
    for (; it != regions.end() && it->first < end; ++it)
        if (it->second.end > start && (it->second.prot & PROT_EXEC)) return true;
    return false;
}

bool Space::allows(uint32_t a, uint32_t n, int need) {
    std::lock_guard g(lock);
    uint64_t pos = a, end = uint64_t(a) + n;
    while (pos < end) {
        auto it = regions.upper_bound(static_cast<uint32_t>(pos));
        if (it == regions.begin()) return false;
        --it;
        if (pos >= it->second.end || (it->second.prot & need) != need) return false;
        pos = it->second.end;
    }
    return true;
}

void invalidate_all(uint32_t start, uint32_t len) {
    // Dynarmic's Jit is not for use from other threads: this thread's own
    // Jit is changed here (from a callback too: it applies it when it stops),
    // the others get the range queued and a halt, and apply it themselves
    // before they run guest code again (apply_invalidations).
    // With one code cache for all (shared_code) the range is dropped from it
    // at once, and every thread leaves the code it is in.
    if (shared_code) {
        InvalidateSharedCode(*shared_code, start, len);
        for_each_thread([](Thread* t, void*) {
            if (t->jit) t->jit->HaltExecution(HALT_INVAL);
        }, nullptr);
        return;
    }
    struct Range {
        uint32_t start, len;
        Thread* me;
    } r{start, len, self};
    for_each_thread([](Thread* t, void* p) {
        auto* r = static_cast<Range*>(p);
        if (!t->jit) return;
        if (t == r->me) {
            t->jit->InvalidateCacheRange(r->start, r->len);
            return;
        }
        {
            std::lock_guard g(t->inval_lock);
            t->inval.emplace_back(r->start, r->len);
        }
        t->jit->HaltExecution(HALT_INVAL);
    }, &r);
    // Spares (ahead.cpp) and idle threads (thread.cpp) are no thread's
    // now: queued, applied before zygote translates into a spare and when a
    // thread takes one.
    auto queue = [](Thread* t, void* p) {
        auto* r = static_cast<Range*>(p);
        std::lock_guard g(t->inval_lock);
        t->inval.emplace_back(r->start, r->len);
    };
    ahead_for_each_spare(queue, &r);
    for_each_idle_thread(queue, &r);
}

void apply_invalidations(Thread* t) {
    std::vector<std::pair<uint32_t, uint32_t>> v;
    {
        std::lock_guard g(t->inval_lock);
        v.swap(t->inval);
    }
    for (auto& [start, len] : v) t->jit->InvalidateCacheRange(start, len);
}

bool Space::fetch(uint32_t a) {
    std::lock_guard g(lock);
    auto it = regions.upper_bound(a);
    if (it == regions.begin()) return false;
    --it;
    if (a >= it->second.end || !(it->second.prot & PROT_EXEC)) return false;
    // A 32-bit Thumb instruction may end on the next page: checked by its
    // own fetch. Writable code: protect before the translator reads it, so
    // that no write slips in between.
    if (smc_protect && (it->second.prot & PROT_WRITE) && !code_pages.count(a & ~(PAGE - 1))) {
        uint32_t page = a & ~(PAGE - 1);
        // A syscall is writing into the page: left writable, and this code
        // invalidated once the call is done (KernelWrite).
        bool busy = false;
        for (InFlight* k : kwrites)
            if (page < k->end && page + PAGE > k->start) {
                k->fetched = true;
                busy = true;
            }
        if (busy) return true;
        // The bit first: whenever the host page is read-only its bit is
        // set, so a fault on it always reaches code_fault.
        code_pages.insert(page);
        mark_code(page, true);
        n_code_pages.fetch_add(1, std::memory_order_relaxed);
        raw(__NR_mprotect, hp(page), PAGE, PROT_READ);
    }
    return true;
}

void Space::forget_code(uint32_t start, uint32_t end) {
    if (!n_code_pages.load(std::memory_order_relaxed)) return;
    for (auto it = code_pages.lower_bound(start); it != code_pages.end() && *it < end;) {
        mark_code(*it, false);
        it = code_pages.erase(it);
        n_code_pages.fetch_sub(1, std::memory_order_relaxed);
    }
}

void KernelWrite::add(uint32_t a, uint32_t len) {
    if (!smc_protect || !len || n == MAX) return;
    // A count far past the buffer (read(fd, buf, INT_MAX) is valid): no
    // more than 64 MiB looked at.
    uint64_t end = std::min<uint64_t>(uint64_t(a) + std::min<uint32_t>(len, 64u << 20), ARENA_SIZE);
    Space::InFlight& k = ranges[n++];
    k = {a & ~uint64_t(PAGE - 1), (end + PAGE - 1) & ~uint64_t(PAGE - 1), false};
    {
        std::lock_guard g(space.lock);
        space.kwrites.push_back(&k);
    }
    // Registered first: a translation after this leaves the pages alone,
    // and code_write releases those protected before.
    code_write(a, static_cast<uint32_t>(end - a));
}

KernelWrite::~KernelWrite() {
    if (!n) return;
    bool any = false;
    {
        std::lock_guard g(space.lock);
        auto& v = space.kwrites;
        for (int i = 0; i < n; i++) {
            v.erase(std::remove(v.begin(), v.end(), &ranges[i]), v.end());
            any |= ranges[i].fetched;
        }
    }
    if (!any) return;
    for (int i = 0; i < n; i++)
        if (ranges[i].fetched)
            invalidate_all(static_cast<uint32_t>(ranges[i].start), static_cast<uint32_t>(ranges[i].end - ranges[i].start));
}

bool release_code_pages() {
    std::vector<uint32_t> pages;
    {
        std::lock_guard g(space.lock);
        pages.assign(space.code_pages.begin(), space.code_pages.end());
    }
    for (uint32_t p : pages) code_write(p, PAGE);
    return !pages.empty();
}

void code_write(uint32_t a, uint32_t n) {
    if (!space.n_code_pages.load(std::memory_order_relaxed) || !n) return;
    uint32_t first = a & ~(PAGE - 1), last = (a + n - 1) & ~(PAGE - 1);
    bool any = false;  // without the lock first: most writes miss
    for (uint64_t p = first; p <= last && !any; p += PAGE) any = space.is_code_page(static_cast<uint32_t>(p));
    if (!any) return;
    std::vector<uint32_t> hit;
    {
        std::lock_guard g(space.lock);
        for (uint64_t p = first; p <= last; p += PAGE) {
            auto it = space.code_pages.find(static_cast<uint32_t>(p));
            if (it == space.code_pages.end()) continue;
            // Writable before the bit goes (see fetch).
            raw(__NR_mprotect, hp(static_cast<uint32_t>(p)), PAGE, PROT_READ | PROT_WRITE);
            space.code_pages.erase(it);
            space.mark_code(static_cast<uint32_t>(p), false);
            space.n_code_pages.fetch_sub(1, std::memory_order_relaxed);
            hit.push_back(static_cast<uint32_t>(p));
        }
    }
    for (uint32_t p : hit) invalidate_all(p, PAGE);
}

bool code_fault(uint64_t addr) {
    // In a signal handler: no locks, only the bitmap and raw syscalls. The
    // page stays in code_pages until flush_code_faults, so no other thread
    // protects it again before then; its writes until then are covered by
    // the invalidation that follows them.
    Thread* t = self;
    if (!t || addr < ARENA || addr - ARENA >= (1ull << 32)) return false;
    uint32_t page = static_cast<uint32_t>(addr - ARENA) & ~(PAGE - 1);
    if (!space.is_code_page(page)) return false;
    if (raw(__NR_mprotect, hp(page), PAGE, PROT_READ | PROT_WRITE) != 0) return false;
    uint32_t n = t->n_faulted.load(std::memory_order_relaxed);
    if (n < Thread::FAULTED) t->faulted[n] = page;
    t->n_faulted.store(n + 1, std::memory_order_release);
    if (t->jit) t->jit->HaltExecution(HALT_INVAL);
    return true;
}

void flush_code_faults(Thread* t) {
    uint32_t n = t->n_faulted.load(std::memory_order_acquire);
    if (!n) return;
    uint32_t pages[Thread::FAULTED];
    uint32_t k = n < Thread::FAULTED ? n : Thread::FAULTED;
    memcpy(pages, t->faulted, k * sizeof pages[0]);
    t->n_faulted.store(0, std::memory_order_relaxed);
    if (n > Thread::FAULTED) {
        release_code_pages();
        return;
    }
    for (uint32_t i = 0; i < k; i++) code_write(pages[i], PAGE);
}

long sys_mmap2(uint32_t addr, uint32_t len, int prot, int flags, int fd, uint32_t pgoff) {
    if (!len) return -EINVAL;
    uint32_t size = page_up(len);
    if (!size) return -ENOMEM;
    std::unique_lock g(space.lock);
    uint32_t at;
    if (flags & (MAP_FIXED | MAP_FIXED_NOREPLACE)) {
        if (addr & (PAGE - 1)) return -EINVAL;
        if (uint64_t(addr) + size > VECTORS) return -ENOMEM;
        if ((flags & MAP_FIXED_NOREPLACE) && !space.is_free(addr, addr + size)) return -EEXIST;
        at = addr;
    } else if (addr && !(addr & (PAGE - 1)) && uint64_t(addr) + size <= MMAP_TOP && addr >= MMAP_LOW &&
               space.is_free(addr, addr + size)) {
        at = addr;
    } else {
        at = space.find(size);
        if (!at) return -ENOMEM;
    }
    // RLIMIT_AS (a mapping over existing ones mostly replaces them: not
    // counted, as with reservations that ART fills in place).
    if (space.is_free(at, at + size) && !space.fits(size)) return -ENOMEM;
    int hflags = (flags & ~(MAP_FIXED_NOREPLACE | MAP_GROWSDOWN | MAP_DENYWRITE | MAP_EXECUTABLE)) | MAP_FIXED;
    // Guest code is read by the translator, never run by the host.
    long r = raw(__NR_mmap, hp(at), size, prot & ~PROT_EXEC, hflags, fd, int64_t(pgoff) * PAGE);
    if (r < 0 && r > -4096) return r;
    bool had_code = space.any_exec(at, at + size);
    space.forget_code(at, at + size);
    space.add(at, at + size, prot);
    g.unlock();
    if (had_code) invalidate_all(at, size);
    return at;
}

long sys_munmap(uint32_t addr, uint32_t len) {
    if ((addr & (PAGE - 1)) || !len) return -EINVAL;
    uint32_t size = page_up(len);
    if (uint64_t(addr) + size > ARENA_SIZE) return -EINVAL;
    bool had_code;
    {
        std::lock_guard g(space.lock);
        raw(__NR_mmap, hp(addr), size, PROT_NONE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
        had_code = space.any_exec(addr, addr + size);
        space.forget_code(addr, addr + size);
        space.remove(addr, addr + size);
    }
    if (had_code) invalidate_all(addr, size);
    return 0;
}

long sys_mprotect(uint32_t addr, uint32_t len, int prot) {
    if (addr & (PAGE - 1)) return -EINVAL;
    uint32_t size = page_up(len);
    std::unique_lock g(space.lock);
    long r = raw(__NR_mprotect, hp(addr), size, prot & ~PROT_EXEC);
    if (r != 0) return r;
    // Code translated from these pages is stale once they may have been
    // written: when they were executable before (W^X JITs flip RX -> RW ->
    // RX, and write in between).
    bool had_code = space.any_exec(addr, addr + size);
    space.forget_code(addr, addr + size);
    space.protect(addr, addr + size, prot);
    g.unlock();
    if (had_code) invalidate_all(addr, size);
    return 0;
}

long sys_mremap(uint32_t old, uint32_t old_len, uint32_t new_len, int flags, uint32_t new_addr) {
    if (old & (PAGE - 1)) return -EINVAL;
    uint32_t osz = page_up(old_len), nsz = page_up(new_len);
    if (!nsz) return -EINVAL;
    std::unique_lock g(space.lock);
    int prot = PROT_READ | PROT_WRITE;
    auto it = space.regions.upper_bound(old);
    if (it == space.regions.begin()) return -EFAULT;
    --it;
    if (old >= it->second.end) return -EFAULT;
    prot = it->second.prot;
    if (nsz > osz && !space.fits(nsz - osz)) return -ENOMEM;  // RLIMIT_AS
    uint32_t to;
    if (flags & MREMAP_FIXED) {
        if (new_addr & (PAGE - 1)) return -EINVAL;
        to = new_addr;
    } else if (nsz <= osz || (uint64_t(old) + nsz <= MMAP_TOP && space.is_free(old + osz, old + nsz))) {
        to = old;  // shrink or grow in place
    } else if (flags & MREMAP_MAYMOVE) {
        to = space.find(nsz);
        if (!to) return -ENOMEM;
    } else {
        return -ENOMEM;
    }
    long r;
    if (to == old) {
        // In place. Growing needs the arena's reservation over the new part
        // gone first; the kernel then extends the mapping into the hole.
        if (nsz > osz) raw(__NR_munmap, hp(old + osz), nsz - osz);
        r = raw(__NR_mremap, hp(old), osz, nsz, 0);
        if (r < 0 && r > -4096) {
            if (nsz > osz)
                raw(__NR_mmap, hp(old + osz), nsz - osz, PROT_NONE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS | MAP_NORESERVE,
                    -1, 0);
            return r;
        }
        if (nsz < osz)
            raw(__NR_mmap, hp(old + nsz), osz - nsz, PROT_NONE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS | MAP_NORESERVE, -1,
                0);
    } else {
        r = raw(__NR_mremap, hp(old), osz, nsz, MREMAP_MAYMOVE | MREMAP_FIXED, hp(to));
        if (r < 0 && r > -4096) return r;
    }
    if (to != old) {
        // The old range is gone on the host: keep it reserved, unmapped.
        raw(__NR_mmap, hp(old), osz, PROT_NONE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
        space.remove(old, old + osz);
    } else if (nsz < osz) {
        space.remove(old + nsz, old + osz);
    }
    // Pages move with their host protection: a write-protected code page
    // (card Y10) must be writable again where the guest may write (before
    // its bit goes, see Space::fetch).
    if (prot & PROT_WRITE) raw(__NR_mprotect, hp(to), nsz, prot & ~PROT_EXEC);
    space.forget_code(old, old + osz);
    space.forget_code(to, to + nsz);
    space.add(to, to + nsz, prot);
    g.unlock();
    if (prot & PROT_EXEC) invalidate_all(old, osz);
    return to;
}

long sys_brk(uint32_t want) {
    std::lock_guard g(space.lock);
    if (want <= space.brk_start) return space.brk_cur;
    uint32_t old_top = page_up(space.brk_cur), new_top = page_up(want);
    if (new_top > old_top) {
        if (!space.is_free(old_top, new_top) || !space.fits(new_top - old_top)) return space.brk_cur;
        long r = raw(__NR_mmap, hp(old_top), new_top - old_top, PROT_READ | PROT_WRITE,
                     MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS, -1, 0);
        if (r < 0 && r > -4096) return space.brk_cur;
        space.add(old_top, new_top, PROT_READ | PROT_WRITE);
    } else if (new_top < old_top) {
        raw(__NR_mmap, hp(new_top), old_top - new_top, PROT_NONE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS | MAP_NORESERVE,
            -1, 0);
        space.remove(new_top, old_top);
    }
    space.brk_cur = want;
    return want;
}

// The kernel's helper page (Documentation/arm/kernel_user_helpers.rst) and
// its signal return code, which old bionic and handlers without
// SA_RESTORER use.
void map_vectors() {
    if (raw(__NR_mmap, hp(VECTORS), PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS, -1, 0) < 0)
        die("vectors page");
    auto put = [](uint32_t a, std::initializer_list<uint32_t> words) {
        for (uint32_t w : words) {
            wr<uint32_t>(a, w);
            a += 4;
        }
    };
    // Signal returns (arch/arm/kernel/sigreturn_codes.S), ARM and Thumb.
    put(VECTORS + 0x500, {0xe3a07077, 0xef000000,    // mov r7, #119; svc 0   (sigreturn)
                          0xdf002777,                // movs r7, #119; svc 0  (Thumb)
                          0xe3a070ad, 0xef000000,    // mov r7, #173; svc 0   (rt_sigreturn)
                          0xdf0027ad});              // movs r7, #173; svc 0  (Thumb)
    put(VECTORS + 0xfa0, {0xf57ff05b, 0xe12fff1e});  // __kuser_memory_barrier: dmb ish; bx lr
    // __kuser_cmpxchg, as arch/arm/kernel/entry-armv.S: eight instructions
    // at most, ending in a branch to the barrier helper.
    put(VECTORS + 0xfc0, {0xf57ff05b,    // dmb ish
                          0xe1923f9f,    // 1: ldrex r3, [r2]
                          0xe0533000,    //    subs r3, r3, r0
                          0x01823f91,    //    strexeq r3, r1, [r2]
                          0x03330001,    //    teqeq r3, #1
                          0x0afffffa,    //    beq 1b
                          0xe2730000,    //    rsbs r0, r3, #0
                          0xeaffffef});  //    b __kuser_memory_barrier (0xffff0fa0)
    put(VECTORS + 0xfe0, {0xee1d0f70, 0xe12fff1e});  // __kuser_get_tls: mrc p15,0,r0,c13,c0,3; bx lr
    put(VECTORS + 0xffc, {2});                       // __kuser_helper_version
    raw(__NR_mprotect, hp(VECTORS), PAGE, PROT_READ);
    std::lock_guard g(space.lock);
    space.add(VECTORS, VECTORS + PAGE, PROT_READ | PROT_EXEC);
}

// /proc/self/maps for the guest: the host's lines for the arena, moved to
// guest addresses, with the guest's own protections.
long guest_maps_fd() {
    FILE* in = fopen("/proc/self/maps", "re");
    if (!in) return -errno;
    std::string out;
    char line[1024];
    std::lock_guard g(space.lock);
    while (fgets(line, sizeof line, in)) {
        unsigned long lo, hi;
        char perms[8];
        int consumed = 0;
        if (sscanf(line, "%lx-%lx %7s %n", &lo, &hi, perms, &consumed) < 3) continue;
        if (lo < ARENA || hi > ARENA + ARENA_SIZE) continue;
        uint32_t glo = static_cast<uint32_t>(lo - ARENA);
        uint64_t ghi = hi - ARENA;
        // Split the host line where the guest's protections change.
        uint64_t pos = glo;
        while (pos < ghi) {
            auto it = space.regions.upper_bound(static_cast<uint32_t>(pos));
            uint64_t end = ghi;
            int prot = -1;
            if (it != space.regions.begin()) {
                auto pr = std::prev(it);
                if (pos < pr->second.end) {
                    prot = pr->second.prot;
                    end = std::min<uint64_t>(end, pr->second.end);
                }
            }
            if (prot < 0) {
                // Reserved, not the guest's: leave it out.
                end = it != space.regions.end() ? std::min<uint64_t>(ghi, it->first) : ghi;
                pos = end;
                continue;
            }
            // The main thread's stack ends at STACK_TOP, as its own line.
            if (pos < STACK_TOP && end > STACK_TOP) end = STACK_TOP;
            char p[5] = {prot & PROT_READ ? 'r' : '-', prot & PROT_WRITE ? 'w' : '-', prot & PROT_EXEC ? 'x' : '-',
                         perms[3], 0};
            char buf[1200];
            // The rest of the host line: offset dev inode path. The offset
            // moves with the split.
            unsigned long off = 0;
            char rest[1024] = "";
            sscanf(line + consumed, "%lx %1023[^\n]", &off, rest);
            off += pos - glo;
            // The line with the initial stack pointer is "[stack]", as the
            // kernel names it: bionic up to 5.1 finds the main thread's
            // stack by that name (pthread_getattr_np, which ART calls).
            if (pos <= guest_start_stack && guest_start_stack < end) snprintf(rest, sizeof rest, "00:00 0          [stack]");
            snprintf(buf, sizeof buf, "%08x-%08x %s %08lx %s\n", static_cast<uint32_t>(pos),
                     static_cast<uint32_t>(end), p, off, rest);
            out += buf;
            pos = end;
        }
    }
    fclose(in);
    int fd = static_cast<int>(raw(__NR_memfd_create, reinterpret_cast<long>("maps"), MFD_CLOEXEC));
    if (fd < 0) return fd;
    raw(__NR_write, fd, reinterpret_cast<long>(out.data()), static_cast<long>(out.size()));
    raw(__NR_lseek, fd, 0, SEEK_SET);
    return fd;
}

}  // namespace a32
