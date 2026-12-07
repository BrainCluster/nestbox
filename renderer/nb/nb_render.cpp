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
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <unistd.h>

#include <chrono>
#include <condition_variable>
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

}  // namespace

extern "C" {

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
    if (!rt || !rt->start()) {
        LOGE("cannot start a render thread");
        delete rt;
        delete stream;
        return JNI_FALSE;
    }
    std::lock_guard<std::mutex> guard(s_stateLock);
    reapFinished();
    s_threads.push_back(rt);
    LOGI("guest GL connection %d attached, %zu active", fd, s_threads.size());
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
