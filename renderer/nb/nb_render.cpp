// Nestbox glue around the emugl renderer: what render_api.cpp and
// RenderServer.cpp do in the emulator, for an Android app.
//
// Differences from the emulator:
//  - guest connections do not arrive on a listening socket; the supervisor
//    hands them over one by one as descriptors (nativeAddClient);
//  - the "sub-window" is the Surface of the app's display;
//  - the renderer's messages go to logcat.
//
// Java side: org.nestbox.app.Renderer.

#include <jni.h>

#include <android/log.h>
#include <android/native_window.h>
#include <android/native_window_jni.h>

#include <errno.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <map>
#include <mutex>
#include <string>
#include <vector>

#include "DispatchTables.h"
#include "FrameBuffer.h"
#include "OpenGLESDispatch/EGLDispatch.h"
#include "RenderThread.h"
#include "RenderWindow.h"
#include "SocketStream.h"
#include "emugl/common/crash_reporter.h"
#include "emugl/common/logging.h"
#include "emugl/common/mutex.h"

#define TAG "NestboxGL"
#define LOGI(...) __android_log_print(ANDROID_LOG_INFO, TAG, __VA_ARGS__)
#define LOGE(...) __android_log_print(ANDROID_LOG_ERROR, TAG, __VA_ARGS__)

// The dispatch tables the renderer's sources refer to (render_api.cpp
// defines them in the emulator).
GLESv2Dispatch s_gles2;
GLESv1Dispatch s_gles1;

namespace {

// A guest connection that already exists.
class FdStream : public SocketStream {
public:
    explicit FdStream(int fd) : SocketStream(fd, 16384) {}
    int listen(char[MAX_ADDRSTR_LEN]) override { return -1; }
    SocketStream* accept() override { return nullptr; }
    int connect(const char*) override { return -1; }
};

RenderWindow* s_window = nullptr;
// The trailer page of the guest's framebuffer memfd (struct FbTrailer in
// runtime/nb-abi/src/devipc.rs): { u32 yoffset; u32 frames; }. Counting
// frames there gives one counter for both rendering modes.
uint32_t* volatile s_trailer = nullptr;
ANativeWindow* s_surface = nullptr;
// One decoder runs at a time, as in the emulator's RenderServer.
emugl::Mutex s_decodeLock;
std::mutex s_stateLock;
std::vector<RenderThread*> s_threads;
// When each guest process seen on a connection started (field 22 of
// /proc/<pid>/stat), to tell it from a later process with the same pid.
std::map<int, unsigned long long> s_procStart;
// Set before a guest starts, read by the render threads (RenderControl.cpp).
std::atomic<bool> s_noHostErrors{false};
std::atomic<bool> s_gles3{false};

void logLine(const char* fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    __android_log_vprint(ANDROID_LOG_INFO, TAG, fmt, ap);
    va_end(ap);
}

void crash(const char* fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    __android_log_vprint(ANDROID_LOG_FATAL, TAG, fmt, ap);
    va_end(ap);
    abort();
}

// The renderer reports problems with printf and fprintf(stderr). In an app
// both go nowhere, so they are redirected into a pipe and copied to logcat.
void* pumpStdio(void* arg) {
    int fd = (int)(intptr_t)arg;
    char buf[1024];
    size_t used = 0;
    for (;;) {
        ssize_t n = read(fd, buf + used, sizeof(buf) - 1 - used);
        if (n <= 0) {
            if (n < 0 && errno == EINTR) continue;
            break;
        }
        used += (size_t)n;
        buf[used] = 0;
        char* line = buf;
        for (char* nl; (nl = strchr(line, '\n')) != nullptr; line = nl + 1) {
            *nl = 0;
            if (*line) __android_log_write(ANDROID_LOG_WARN, TAG, line);
        }
        used = strlen(line);
        if (used == sizeof(buf) - 1) {  // one very long line
            __android_log_write(ANDROID_LOG_WARN, TAG, line);
            used = 0;
        }
        memmove(buf, line, used);
    }
    return nullptr;
}

void redirectStdio() {
    static bool done = false;
    if (done) return;
    done = true;
    int p[2];
    if (pipe(p) != 0) return;
    dup2(p[1], STDOUT_FILENO);
    dup2(p[1], STDERR_FILENO);
    close(p[1]);
    setvbuf(stdout, nullptr, _IOLBF, 0);
    setvbuf(stderr, nullptr, _IONBF, 0);
    pthread_t t;
    pthread_create(&t, nullptr, pumpStdio, (void*)(intptr_t)p[0]);
    pthread_detach(t);
}

// The host pid of the process at the other end of |fd|, 0 if unknown. The
// shim connects the pipe socket from the guest process itself
// (nb-shim/src/gfpipe.rs), so this is the guest process.
int peerPid(int fd) {
    struct ucred cred = {};
    socklen_t len = sizeof(cred);
    if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &cred, &len) != 0) return 0;
    return cred.pid > 0 ? cred.pid : 0;
}

// Field 22 of /proc/<pid>/stat (start time) and the state letter; false if
// the process does not exist.
bool procStat(int pid, unsigned long long* start, char* state, bool* known) {
    char path[32];
    snprintf(path, sizeof(path), "/proc/%d/stat", pid);
    FILE* f = fopen(path, "re");
    *known = true;
    if (!f) {
        // Without the right to look, take it as alive.
        *known = errno == ENOENT;
        return false;
    }
    char buf[1024];
    size_t n = fread(buf, 1, sizeof(buf) - 1, f);
    fclose(f);
    buf[n] = 0;
    const char* p = strrchr(buf, ')');
    if (!p || p[1] != ' ') {
        *known = false;
        return false;
    }
    *state = p[2];
    // Fields after the name: 3 is the state, 22 the start time.
    p += 2;
    for (int field = 3; field < 22 && p; field++) {
        p = strchr(p, ' ');
        if (p) p++;
    }
    *start = p ? strtoull(p, nullptr, 10) : 0;
    return true;
}

// Whether guest process |pid| is gone: no such process, a zombie, or
// another process that has the pid now.
bool processGone(int pid) {
    unsigned long long start = 0;
    char state = 0;
    bool known = true;
    if (!procStat(pid, &start, &state, &known)) return known;
    if (state == 'Z' || state == 'X') return true;
    auto it = s_procStart.find(pid);
    return it != s_procStart.end() && it->second != start;
}

void reapFinished() {
    for (auto it = s_threads.begin(); it != s_threads.end();) {
        if ((*it)->isFinished()) {
            delete *it;
            it = s_threads.erase(it);
        } else {
            ++it;
        }
    }
}

// Drops what guest processes left behind when they died: the color buffer
// references and images of those that have no connection left. Returns
// whether some may still be about to die.
bool releaseGone() {
    std::vector<int> gone;
    bool more = false;
    {
        std::lock_guard<std::mutex> guard(s_stateLock);
        reapFinished();
        auto connected = [](int p) {
            for (RenderThread* t : s_threads) {
                if (t->pid() == p) return true;
            }
            return false;
        };
        for (int p : FrameBuffer::getFB()->processesWithReferences()) {
            if (p == 0 || connected(p)) continue;
            if (processGone(p)) {
                gone.push_back(p);
            } else {
                more = true;
            }
        }
        for (int p : gone) s_procStart.erase(p);
        // Processes that never held a reference: forget those that are gone.
        for (auto it = s_procStart.begin(); it != s_procStart.end();) {
            if (!connected(it->first) && processGone(it->first)) {
                it = s_procStart.erase(it);
            } else {
                ++it;
            }
        }
    }
    for (int p : gone) {
        int freed = 0;
        s_decodeLock.lock();
        int dropped = FrameBuffer::getFB()->releaseProcess(p, &freed);
        s_decodeLock.unlock();
        LOGI("guest process %d is gone: dropped %d color buffer references, %d buffers freed",
             p, dropped, freed);
    }
    return more;
}

// Cleans up after each guest connection that ends. Without it a guest that
// stopped, or whose last app was closed, kept its graphics memory until the
// next connection came.
std::mutex s_goneLock;
std::condition_variable s_goneCond;
bool s_clientGone = false;

void* cleanUp(void*) {
    for (;;) {
        {
            std::unique_lock<std::mutex> lock(s_goneLock);
            s_goneCond.wait(lock, [] { return s_clientGone; });
            s_clientGone = false;
        }
        // A process closes its connections a moment before it is gone, and
        // a closed buffer has 2 s of grace. One that stays alive without a
        // connection is looked at again when the next connection ends.
        for (int i = 0; i < 10; i++) {
            usleep(500 * 1000);
            bool more = releaseGone();
            int waiting = 0;
            s_decodeLock.lock();
            FrameBuffer::getFB()->sweepClosed(&waiting);
            s_decodeLock.unlock();
            if (!more && !waiting) break;
        }
        LOGI("guests hold %s", FrameBuffer::getFB()->holdings().c_str());
    }
    return nullptr;
}

}  // namespace

extern "C" {

void nb_client_gone(void) {
    {
        std::lock_guard<std::mutex> guard(s_goneLock);
        s_clientGone = true;
    }
    s_goneCond.notify_one();
}

bool nb_no_host_errors(void) { return s_noHostErrors; }

bool nb_gles3(void) { return s_gles3; }

void nb_frame_posted(void) {
    uint32_t* t = s_trailer;
    if (t) __atomic_add_fetch(&t[1], 1, __ATOMIC_RELAXED);
}

// Takes ownership of |fd|, the guest framebuffer memfd; |trailerOffset|
// is where its trailer page starts.
JNIEXPORT jboolean JNICALL
Java_org_nestbox_app_Renderer_nativeSetFrameCounter(JNIEnv*, jobject, jint fd, jint trailerOffset) {
    void* p = mmap(nullptr, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, trailerOffset);
    close(fd);
    if (p == MAP_FAILED) {
        LOGE("cannot map the frame counter: %s", strerror(errno));
        return JNI_FALSE;
    }
    uint32_t* old = s_trailer;
    s_trailer = (uint32_t*)p;
    if (old) munmap(old, 4096);
    return JNI_TRUE;
}

// Starts the renderer with a guest display of width x height, or, when it
// runs already (it lives as long as the app's process), gives the next
// guest that size: a guest reads it once, when it starts.
JNIEXPORT jboolean JNICALL
Java_org_nestbox_app_Renderer_nativeStart(JNIEnv*, jobject, jint width, jint height) {
    std::lock_guard<std::mutex> guard(s_stateLock);
    if (s_window) {
        FrameBuffer* fb = FrameBuffer::getFB();
        if (!fb) return JNI_FALSE;
        if (fb->getWidth() != width || fb->getHeight() != height) {
            LOGI("renderer display %dx%d -> %dx%d", fb->getWidth(), fb->getHeight(), width, height);
            fb->setDisplaySize(width, height);
        }
        return JNI_TRUE;
    }
    redirectStdio();
    set_emugl_crash_reporter(crash);
    set_emugl_logger(logLine);
    set_emugl_cxt_logger(logLine);
    if (!init_egl_dispatch() || !gles1_dispatch_init(&s_gles1) || !gles2_dispatch_init(&s_gles2)) {
        LOGE("cannot load the host's EGL and GLES libraries");
        return JNI_FALSE;
    }
    // A thread of its own owns the framebuffer's EGL state; the sub-window
    // is attached later, when the display has a Surface.
    RenderWindow* w = new RenderWindow(width, height, true, true);
    if (!w->isValid()) {
        LOGE("cannot initialise the emulated framebuffer");
        delete w;
        return JNI_FALSE;
    }
    const char *vendor = "", *renderer = "", *version = "";
    w->getHardwareStrings(&vendor, &renderer, &version);
    LOGI("renderer started %dx%d on %s / %s / %s", width, height, vendor, renderer, version);
    s_window = w;
    pthread_t cleaner;
    if (pthread_create(&cleaner, nullptr, cleanUp, nullptr) == 0) pthread_detach(cleaner);
    return JNI_TRUE;
}

// Takes ownership of |fd|, a guest GL connection, and serves it on a new
// thread until the guest closes it. Blocks until the guest has sent the
// four bytes of client flags that open every connection.
JNIEXPORT jboolean JNICALL
Java_org_nestbox_app_Renderer_nativeAddClient(JNIEnv*, jobject, jint fd) {
    if (!s_window) {
        close(fd);
        return JNI_FALSE;
    }
    FdStream* stream = new FdStream(fd);
    unsigned int clientFlags = 0;
    if (!stream->readFully(&clientFlags, sizeof(clientFlags))) {
        LOGE("guest GL connection closed before its flags");
        delete stream;
        return JNI_FALSE;
    }
    RenderThread* rt = RenderThread::create(stream, &s_decodeLock);
    int pid = peerPid(fd);
    if (rt) rt->setPid(pid);
    if (pid) {
        unsigned long long start = 0;
        char state = 0;
        bool known = true;
        if (procStat(pid, &start, &state, &known)) {
            std::lock_guard<std::mutex> guard(s_stateLock);
            s_procStart[pid] = start;
        }
    }
    if (!rt || !rt->start()) {
        LOGE("cannot start a render thread");
        delete rt;
        delete stream;
        return JNI_FALSE;
    }
    std::vector<int> gone;
    {
        std::lock_guard<std::mutex> guard(s_stateLock);
        reapFinished();
        s_threads.push_back(rt);
        LOGI("guest GL connection %d attached, %zu active", fd, s_threads.size());
    }
    releaseGone();
    return JNI_TRUE;
}

// Shows the guest's display on |surface| (width x height pixels), its frame
// turned clockwise by |rotation| degrees (display rotation,
// display-input.md section 11), or detaches it when |surface| is null. The
// guest keeps rendering either way.
JNIEXPORT jboolean JNICALL
Java_org_nestbox_app_Renderer_nativeSetSurface(JNIEnv* env, jobject, jobject surface,
                                               jint width, jint height, jint fbWidth,
                                               jint fbHeight, jint rotation) {
    std::lock_guard<std::mutex> guard(s_stateLock);
    if (!s_window) return JNI_FALSE;
    if (s_surface) {
        s_window->removeSubWindow();
        ANativeWindow_release(s_surface);
        s_surface = nullptr;
    }
    if (!surface) return JNI_TRUE;
    ANativeWindow* win = ANativeWindow_fromSurface(env, surface);
    if (!win) return JNI_FALSE;
    // The renderer sets its viewport from the "framebuffer size" arguments;
    // the guest's frame is to fill the whole surface, whatever its size.
    (void)fbWidth;
    (void)fbHeight;
    LOGI("display surface %dx%d, rotation %d", width, height, rotation);
    if (!s_window->setupSubWindow(win, 0, 0, width, height, width, height, 1.0f,
                                  (float)rotation)) {
        LOGE("cannot attach the display surface");
        ANativeWindow_release(win);
        return JNI_FALSE;
    }
    s_surface = win;
    s_window->repaint();
    return JNI_TRUE;
}

JNIEXPORT void JNICALL
Java_org_nestbox_app_Renderer_nativeSetNoHostErrors(JNIEnv*, jobject, jboolean on) {
    s_noHostErrors = on == JNI_TRUE;
}

// Offers the next guest GLES 3 if |on| and the driver has it; true if so.
JNIEXPORT jboolean JNICALL
Java_org_nestbox_app_Renderer_nativeSetGles3(JNIEnv*, jobject, jboolean on) {
    FrameBuffer* fb = FrameBuffer::getFB();
    s_gles3 = on == JNI_TRUE && fb && fb->getCaps().gles3;
    return s_gles3 ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT void JNICALL
Java_org_nestbox_app_Renderer_nativeRepaint(JNIEnv*, jobject) {
    std::lock_guard<std::mutex> guard(s_stateLock);
    if (s_window && s_surface) s_window->repaint();
}

}  // extern "C"

// Screenshots of what the guest posts (card G11): the post callback reads
// the posted color buffer back, so it is only set while one is wanted. The
// file: width, height and row direction as three int32, then RGBA rows.
namespace {
std::mutex s_shotLock;
std::condition_variable s_shotDone;
std::string s_shotPath;
bool s_shotWritten = false;

void onShot(void*, int width, int height, int ydir, int, int, unsigned char* pixels) {
    std::lock_guard<std::mutex> guard(s_shotLock);
    if (s_shotPath.empty() || s_shotWritten) return;
    FILE* f = fopen(s_shotPath.c_str(), "wb");
    if (f) {
        const int32_t head[3] = {width, height, ydir};
        fwrite(head, sizeof head, 1, f);
        fwrite(pixels, 4, (size_t)width * height, f);
        fclose(f);
    }
    s_shotWritten = true;
    s_shotDone.notify_all();
}
}  // namespace

extern "C" JNIEXPORT jboolean JNICALL
Java_org_nestbox_app_Renderer_nativeShot(JNIEnv* env, jobject, jstring path) {
    const char* p = env->GetStringUTFChars(path, nullptr);
    {
        std::lock_guard<std::mutex> guard(s_shotLock);
        s_shotPath = p;
        s_shotWritten = false;
    }
    env->ReleaseStringUTFChars(path, p);
    {
        std::lock_guard<std::mutex> guard(s_stateLock);
        if (!s_window) return JNI_FALSE;
        s_window->setPostCallback(onShot, nullptr);
        // The last frame again: drawn into the display when one is attached,
        // else only read back (an idle guest posts nothing new).
        if (s_surface) {
            s_window->repaint();
        } else if (FrameBuffer* fb = FrameBuffer::getFB()) {
            fb->repost();
        }
    }
    bool done;
    {
        std::unique_lock<std::mutex> lock(s_shotLock);
        done = s_shotDone.wait_for(lock, std::chrono::seconds(5), [] { return s_shotWritten; });
        s_shotPath.clear();
    }
    std::lock_guard<std::mutex> guard(s_stateLock);
    if (s_window) s_window->setPostCallback(nullptr, nullptr);
    return done ? JNI_TRUE : JNI_FALSE;
}
