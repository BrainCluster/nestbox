// Nestbox (not from upstream): see FrameFence.h.
//
// The guest ends a frame with glFinish: its driver has no other way to tell
// the next user of the buffer that the picture is there. Waiting for the GPU
// there held the lock of all render threads, so one program's frame stopped
// every other's. All users of a buffer are contexts of this process, so a
// fence that the others make the GPU wait for gives the same order.
#include "FrameFence.h"

#include <deque>
#include <mutex>
#include <string.h>
#include <unordered_map>

#include <EGL/eglext.h>

#include "FrameBuffer.h"
#include "OpenGLESDispatch/EGLDispatch.h"

namespace {

struct Fence {
    uint64_t seq;
    EGLSyncKHR sync;
    EGLContext context;
};

// More than the frames in flight of a few programs. The oldest is waited for
// when it has to go, which also keeps a program from queueing endlessly.
const size_t kMaxFences = 16;
const EGLTimeKHR kMaxWait = 1000000000;  // 1 s, for a driver that hangs

std::mutex s_mutex;
std::deque<Fence> s_fences;
uint64_t s_seq = 0;
// The newest fence each context waits for already.
std::unordered_map<EGLContext, uint64_t> s_seen;

struct Calls {
    PFNEGLCREATESYNCKHRPROC create = nullptr;
    PFNEGLDESTROYSYNCKHRPROC destroy = nullptr;
    PFNEGLCLIENTWAITSYNCKHRPROC clientWait = nullptr;
    PFNEGLWAITSYNCKHRPROC wait = nullptr;
    bool ok = false;

    explicit Calls(EGLDisplay display) {
        const char* ext = s_egl.eglQueryString(display, EGL_EXTENSIONS);
        if (!ext || !strstr(ext, "EGL_KHR_fence_sync") || !strstr(ext, "EGL_KHR_wait_sync")) return;
        create = (PFNEGLCREATESYNCKHRPROC)s_egl.eglGetProcAddress("eglCreateSyncKHR");
        destroy = (PFNEGLDESTROYSYNCKHRPROC)s_egl.eglGetProcAddress("eglDestroySyncKHR");
        clientWait = (PFNEGLCLIENTWAITSYNCKHRPROC)s_egl.eglGetProcAddress("eglClientWaitSyncKHR");
        wait = (PFNEGLWAITSYNCKHRPROC)s_egl.eglGetProcAddress("eglWaitSyncKHR");
        ok = create && destroy && clientWait && wait;
    }
};

EGLDisplay display() {
    FrameBuffer* fb = FrameBuffer::getFB();
    return fb ? fb->getDisplay() : EGL_NO_DISPLAY;
}

const Calls& calls(EGLDisplay d) {
    static const Calls c(d);
    return c;
}

}  // namespace

bool nbFencePublish() {
    const EGLDisplay d = display();
    const EGLContext context = s_egl.eglGetCurrentContext();
    if (d == EGL_NO_DISPLAY || context == EGL_NO_CONTEXT || !calls(d).ok) return false;
    const Calls& c = calls(d);
    const EGLSyncKHR sync = c.create(d, EGL_SYNC_FENCE_KHR, NULL);
    if (sync == EGL_NO_SYNC_KHR) return false;
    // Submits the context's work, the fence with it: a fence that stays
    // queued would never come for the contexts waiting for it.
    if (c.clientWait(d, sync, EGL_SYNC_FLUSH_COMMANDS_BIT_KHR, 0) == EGL_FALSE) {
        c.destroy(d, sync);
        return false;
    }
    std::lock_guard<std::mutex> lock(s_mutex);
    s_fences.push_back({++s_seq, sync, context});
    while (s_fences.size() > 1) {
        const Fence& oldest = s_fences.front();
        const EGLTimeKHR timeout = s_fences.size() > kMaxFences ? kMaxWait : 0;
        if (c.clientWait(d, oldest.sync, 0, timeout) == EGL_TIMEOUT_EXPIRED_KHR && !timeout) break;
        c.destroy(d, oldest.sync);
        s_fences.pop_front();
    }
    return true;
}

void nbFenceWait() {
    const EGLContext context = s_egl.eglGetCurrentContext();
    if (context == EGL_NO_CONTEXT) return;
    std::lock_guard<std::mutex> lock(s_mutex);
    if (s_fences.empty()) return;
    uint64_t& seen = s_seen[context];
    if (seen == s_seq) return;
    const EGLDisplay d = display();
    const Calls& c = calls(d);
    for (const Fence& f : s_fences) {
        if (f.seq <= seen || f.context == context) continue;
        // A context that cannot make the GPU wait waits itself.
        if (!c.wait(d, f.sync, 0)) c.clientWait(d, f.sync, 0, kMaxWait);
    }
    seen = s_seq;
}

void nbFenceForget(EGLContext context) {
    std::lock_guard<std::mutex> lock(s_mutex);
    s_seen.erase(context);
}
