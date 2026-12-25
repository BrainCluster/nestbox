// Guest code nb-a32 translates differently from what memory holds: races in
// apps that real phones' timing hides and translation's exposes. Each is
// matched on its exact instructions, so other code is never touched, and
// changes only what the translation runs (memory, and so the app's own
// view of its code, stays as it is).
#include "a32.h"

#include <atomic>

namespace a32 {

namespace {

// Unity 3.x (Temple Run and other games of 2011-2013), libunity's file
// reader thread "asyncProcessor". Per request, it reads, then:
//
//     mov  r3, #0
//     str  r3, [r4, #0xc]     ; req->buf = 0: "done"
//     str  r0, [r4, #0x14]    ; req->result = bytes read
//     mov  r0, r5
//     bl   pthread_mutex_lock ; then: pop req from the queue, signal req->cond
//     ldr  r3, [pc, #0xc8]
//
// The waiting thread returns as soon as it sees buf == 0, unlocked, and
// may at once queue its next read in the same request and wait on the same
// condition variable, once, with no loop. The signal for the read just done,
// still to come, then wakes it for the new one: it takes result -1 for a
// failure, seeks back to the start of the zip entry and feeds that to its
// half-done inflater ("Inflate Error: invalid distance code", forever, and
// the game stays on a black screen). Natively the reader gets from buf = 0
// to the signal long before the waiter is back; translated, about one start
// in four lost the race on a multi-core phone.
//
// Translated instead with "done" set under the lock, right before the pop
// and the signal, which the waiter's next request must wait for:
//
//     str  r0, [r4, #0x14]
//     mov  r0, r5
//     bl   pthread_mutex_lock (the same target)
//     mov  r3, #0             ; r3 is loaded anew right after
//     str  r3, [r4, #0xc]
constexpr uint32_t UNITY_ASYNC[] = {0xe3a03000, 0xe584300c, 0xe5840014, 0xe1a00005};
constexpr uint32_t UNITY_ASYNC_NEXT = 0xe59f30c8;
std::atomic<bool> unity_async_logged{false};

std::optional<uint32_t> unity_async(uint32_t a, uint32_t w) {
    if (a & 3) return std::nullopt;  // ARM code only
    uint32_t k = 4;  // the word's place in the sequence; the bl's is 4
    for (uint32_t i = 0; i < 4; i++)
        if (w == UNITY_ASYNC[i]) k = i;
    if (k == 4 && (w >> 24) != 0xeb) return std::nullopt;
    uint32_t s = a - 4 * k;
    // All on a's page, which is executable (only that one is known to be).
    if ((s & ~(PAGE - 1)) != (a & ~(PAGE - 1)) || ((s + 20) & ~(PAGE - 1)) != (a & ~(PAGE - 1)))
        return std::nullopt;
    for (uint32_t i = 0; i < 4; i++)
        if (rd<uint32_t>(s + 4 * i) != UNITY_ASYNC[i]) return std::nullopt;
    uint32_t bl = rd<uint32_t>(s + 16);
    if ((bl >> 24) != 0xeb || rd<uint32_t>(s + 20) != UNITY_ASYNC_NEXT) return std::nullopt;
    if (!unity_async_logged.exchange(true)) logf("quirk: Unity asyncProcessor at %#x\n", s);
    switch (k) {
    case 0: return UNITY_ASYNC[2];
    case 1: return UNITY_ASYNC[3];
    case 2: return 0xeb000000 | ((bl + 2) & 0xffffff);  // two words earlier, the same target
    case 3: return UNITY_ASYNC[0];
    default: return UNITY_ASYNC[1];
    }
}

// Marmalade (Airplay SDK), the engine of many games of 2009-2012. Its games
// run on a stack of their own; a call into the system goes through
// s3eStackSwitchCallS3EFuncR12_4Args_Fast_*, which moves to the thread's own
// stack for the call:
//
//     push  {r4, lr}
//     ldr   lr, =saved ; ldr r4, [lr]
//     ldr   lr, =low   ; ldr lr, [lr] ; cmp sp, lr
//     poplo {r4, lr}                   ; not this thread's: the slow way
//     blo   s3eStackSwitchCallS3EFuncR12
//     ldr   lr, =high  ; ldr lr, [lr] ; cmp sp, lr
//     pophi {r4, lr}
//     bhi   s3eStackSwitchCallS3EFuncR12
//
// saved, low and high are one set of globals for the thread that switched
// last. Each thread writes its own there, one word after the other and
// without a lock, so two threads can leave a mixed set, and one then runs on
// the other's stack: a crash within seconds of the start in about one start
// in ten, translated; in none of 45 natively.
//
// The slow way finds the same three per thread and works for every call.
// Translated, the first check always takes it: "pop" and "b".
constexpr uint32_t MARM_FAST[] = {0xe92d4010, 0xe59fe000, 0xe59e4000, 0xe59fe000, 0xe59ee000,
                                  0xe15d000e, 0x38bd4010, 0x3a000000, 0xe59fe000, 0xe59ee000,
                                  0xe15d000e, 0x88bd4010, 0x8a000000};
constexpr uint32_t MARM_N = sizeof MARM_FAST / sizeof *MARM_FAST;
constexpr uint32_t MARM_POP = 6, MARM_B = 7;
std::atomic<bool> marmalade_logged{false};

std::optional<uint32_t> marmalade_stack(uint32_t a, uint32_t w) {
    const uint32_t k = w == MARM_FAST[MARM_POP] ? MARM_POP : MARM_B;
    if ((k == MARM_B && (w >> 24) != 0x3a) || (a & 3)) return std::nullopt;
    const uint32_t s = a - 4 * k, last = s + 4 * (MARM_N - 1);
    // The function may lie on two pages; a's own is executable.
    for (uint32_t p : {s, last})
        if ((p & ~(PAGE - 1)) != (a & ~(PAGE - 1)) && !space.fetch(p)) return std::nullopt;
    for (uint32_t i = 0; i < MARM_N; i++) {
        const uint32_t kind = MARM_FAST[i];
        // Any offset in the loads of a literal, any target in the branches.
        const uint32_t mask = kind == 0xe59fe000 ? 0xfffff000 : (kind & 0xffffff) ? 0xffffffff : 0xff000000;
        if ((rd<uint32_t>(s + 4 * i) & mask) != kind) return std::nullopt;
    }
    if (!marmalade_logged.exchange(true)) logf("quirk: Marmalade stack switch at %#x\n", s);
    return (w & 0x0fffffff) | 0xe0000000;  // the same, always
}

}  // namespace

std::optional<uint32_t> quirk_code(uint32_t a, uint32_t w) {
    if (auto q = unity_async(a, w)) return q;
    return marmalade_stack(a, w);
}

}  // namespace a32
