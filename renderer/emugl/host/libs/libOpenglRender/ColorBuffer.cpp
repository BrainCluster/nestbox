/*
* Copyright (C) 2011 The Android Open Source Project
*
* Licensed under the Apache License, Version 2.0 (the "License");
* you may not use this file except in compliance with the License.
* You may obtain a copy of the License at
*
* http://www.apache.org/licenses/LICENSE-2.0
*
* Unless required by applicable law or agreed to in writing, software
* distributed under the License is distributed on an "AS IS" BASIS,
* WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
* See the License for the specific language governing permissions and
* limitations under the License.
*/
#include "ColorBuffer.h"
#include "FrameFence.h"

#include "DispatchTables.h"
#include <stdint.h>
#include <string.h>

// Nestbox: color buffers live in AHardwareBuffers (see ColorBuffer::create).
#define EGL_EGLEXT_PROTOTYPES 1
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <android/hardware_buffer.h>
#include "OpenGLESDispatch/EGLDispatch.h"

// Declared by hand: the EGL headers were already included without their
// extension prototypes. Available from API 26.
extern "C" EGLClientBuffer eglGetNativeClientBufferANDROID(const struct AHardwareBuffer* buffer);

// Allocates a hardware buffer in |format|, makes |tex| (bound here to
// GL_TEXTURE_2D) its GL view, and returns the EGLImage other contexts use to
// reach the same memory. NULL image on failure.
// Nestbox: whether the host EGL makes images of Android native buffers. The
// phone's does; SwiftShader's, built with the NDK (card G15), does not, and
// there a texture's own storage is ordinary memory that every context sees.
static bool nbNativeBufferImages(EGLDisplay display) {
    static int known = -1;
    if (known < 0) {
        const char* ext = s_egl.eglQueryString(display, EGL_EXTENSIONS);
        known = ext && strstr(ext, "EGL_ANDROID_image_native_buffer") ? 1 : 0;
    }
    return known == 1;
}

// Nestbox: the texture backed by its own storage, with an EGLImage made
// from it in the current context (the emulator's way).
static EGLImageKHR nbBackTextureGl(EGLDisplay display, GLuint tex, int width, int height,
                                   uint32_t format) {
    s_gles2.glBindTexture(GL_TEXTURE_2D, tex);
    if (format == AHARDWAREBUFFER_FORMAT_R5G6B5_UNORM) {
        s_gles2.glTexImage2D(GL_TEXTURE_2D, 0, GL_RGB, width, height, 0, GL_RGB,
                             GL_UNSIGNED_SHORT_5_6_5, NULL);
    } else {
        s_gles2.glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, width, height, 0, GL_RGBA,
                             GL_UNSIGNED_BYTE, NULL);
    }
    const EGLint attrs[] = { EGL_IMAGE_PRESERVED_KHR, EGL_TRUE, EGL_NONE };
    return s_egl.eglCreateImageKHR(display, s_egl.eglGetCurrentContext(), EGL_GL_TEXTURE_2D_KHR,
                                   (EGLClientBuffer)(uintptr_t)tex, attrs);
}

static EGLImageKHR nbBackTexture(EGLDisplay display, GLuint tex, int width, int height,
                                 uint32_t format, AHardwareBuffer** out) {
    if (!nbNativeBufferImages(display)) {
        *out = NULL;
        return nbBackTextureGl(display, tex, width, height, format);
    }
    AHardwareBuffer_Desc desc = {};
    desc.width = width;
    desc.height = height;
    desc.layers = 1;
    desc.format = format;
    desc.usage = AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE | AHARDWAREBUFFER_USAGE_GPU_COLOR_OUTPUT;
    AHardwareBuffer* buffer = NULL;
    if (AHardwareBuffer_allocate(&desc, &buffer) != 0 || !buffer) {
        // Nestbox: a GPU without 16-bit buffers gets the 32-bit format.
        if (format != AHARDWAREBUFFER_FORMAT_R5G6B5_UNORM) {
            return EGL_NO_IMAGE_KHR;
        }
        return nbBackTexture(display, tex, width, height,
                             AHARDWAREBUFFER_FORMAT_R8G8B8X8_UNORM, out);
    }
    const EGLint attrs[] = { EGL_IMAGE_PRESERVED_KHR, EGL_TRUE, EGL_NONE };
    EGLImageKHR image = s_egl.eglCreateImageKHR(display, EGL_NO_CONTEXT, EGL_NATIVE_BUFFER_ANDROID,
                                          eglGetNativeClientBufferANDROID(buffer), attrs);
    if (image == EGL_NO_IMAGE_KHR) {
        AHardwareBuffer_release(buffer);
        return EGL_NO_IMAGE_KHR;
    }
    s_gles2.glBindTexture(GL_TEXTURE_2D, tex);
    s_gles2.glEGLImageTargetTexture2DOES(GL_TEXTURE_2D, image);
    *out = buffer;
    return image;
}

// Nestbox: ids for EGLImages, never reused (a freed image's handle can be).
#include "RenderContext.h"
static uint64_t nbNextImageId() {
    static std::atomic<uint64_t> next(1);
    const uint64_t id = next++;
    nbImageMade(id);
    return id;
}

// Nestbox: the one helper this file used from the translator's GLutils.h.
static inline void* SafePointerFromUInt(unsigned int handle) {
    return (void*)(uintptr_t)(handle);
}
#include "RenderThreadInfo.h"
#include "TextureDraw.h"
#include "TextureResize.h"

#include "OpenGLESDispatch/EGLDispatch.h"

#include <stdio.h>
#include <vector>
#include <atomic>

namespace {

// Lazily create and bind a framebuffer object to the current host context.
// |fbo| is the address of the framebuffer object name.
// |tex| is the name of a texture that is attached to the framebuffer object
// on creation only. I.e. all rendering operations will target it.
// returns true in case of success, false on failure.
bool bindFbo(GLuint* fbo, GLuint tex) {
    if (*fbo) {
        // fbo already exist - just bind
        s_gles2.glBindFramebuffer(GL_FRAMEBUFFER, *fbo);
        return true;
    }

    s_gles2.glGenFramebuffers(1, fbo);
    s_gles2.glBindFramebuffer(GL_FRAMEBUFFER, *fbo);
    s_gles2.glFramebufferTexture2D(GL_FRAMEBUFFER,
                                   GL_COLOR_ATTACHMENT0_OES,
                                   GL_TEXTURE_2D, tex, 0);
    GLenum status = s_gles2.glCheckFramebufferStatus(GL_FRAMEBUFFER);
    if (status != GL_FRAMEBUFFER_COMPLETE_OES) {
        ERR("ColorBuffer::bindFbo: FBO not complete: %#x\n", status);
        s_gles2.glBindFramebuffer(GL_FRAMEBUFFER, 0);
        s_gles2.glDeleteFramebuffers(1, fbo);
        *fbo = 0;
        return false;
    }
    return true;
}

void unbindFbo() {
    s_gles2.glBindFramebuffer(GL_FRAMEBUFFER, 0);
}

// Helper class to use a ColorBuffer::Helper context.
// Usage is pretty simple:
//
//     {
//        ScopedHelperContext context(m_helper);
//        if (!context.isOk()) {
//            return false;   // something bad happened.
//        }
//        .... do something ....
//     }   // automatically calls m_helper->teardownContext();
//
class ScopedHelperContext {
public:
    ScopedHelperContext(ColorBuffer::Helper* helper) : mHelper(helper) {
        if (!helper->setupContext()) {
            mHelper = NULL;
        }
    }

    bool isOk() const { return mHelper != NULL; }

    ~ScopedHelperContext() {
        release();
    }

    void release() {
        if (mHelper) {
            mHelper->teardownContext();
            mHelper = NULL;
        }
    }
private:
    ColorBuffer::Helper* mHelper;
};

}  // namespace

// static
ColorBuffer* ColorBuffer::create(EGLDisplay p_display,
                                 int p_width,
                                 int p_height,
                                 GLenum p_internalFormat,
                                 bool has_eglimage_texture_2d,
                                 Helper* helper) {
    GLenum texInternalFormat = 0;

    switch (p_internalFormat) {
        case GL_RGB:
        case GL_RGB565_OES:
            texInternalFormat = GL_RGB;
            break;

        case GL_RGBA:
        case GL_RGB5_A1_OES:
        case GL_RGBA4_OES:
            texInternalFormat = GL_RGBA;
            break;

        // Nestbox: Android 12's surfaceflinger allocates half-float and
        // 10-bit buffers (wide color) and renders into them; without them
        // the guest's gralloc failed and surfaceflinger and the composer
        // crashed on null buffers (card E11). They are kept as 8-bit RGBA:
        // a guest's own upload of half floats into one would not match.
        case 0x881a:  // GL_RGBA16F
        case 0x8059:  // GL_RGB10_A2
            texInternalFormat = GL_RGBA;
            break;

        default:
            ERR("ColorBuffer: unsupported format %#x (%dx%d)\n", p_internalFormat, p_width,
                p_height);
            return NULL;
    }

    ScopedHelperContext context(helper);
    if (!context.isOk()) {
        return NULL;
    }

    ColorBuffer *cb = new ColorBuffer(p_display, helper);

    s_gles2.glGenTextures(1, &cb->m_tex);
    s_gles2.glBindTexture(GL_TEXTURE_2D, cb->m_tex);

    // Nestbox: the texture is a view of an AHardwareBuffer. An EGLImage made
    // from a plain GL texture does not carry later writes from one context
    // to another on tile-based mobile GPUs (the guest's compositor kept
    // seeing each buffer's first frame); a native buffer is shared memory
    // for every context that binds it.
    //
    // GL_RGB buffers are RGB565: the guest's gralloc asks for GL_RGB for its
    // 16-bit windows (and for 24-bit ones, which are rare), and the host
    // window surface of such a guest is 16-bit too. The GPU refuses to copy
    // (glCopyTexSubImage2D, blitFromCurrentReadBuffer) a 16-bit surface into
    // a 32-bit image with GL_INVALID_OPERATION, so every frame of a 16-bit
    // window stayed black (card E5: Angry Birds, a GLES 1 game).
    const uint32_t format = texInternalFormat == GL_RGB ? AHARDWAREBUFFER_FORMAT_R5G6B5_UNORM
                                                        : AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM;
    cb->m_eglImage = nbBackTexture(p_display, cb->m_tex, p_width, p_height, format,
                                   (AHardwareBuffer**)&cb->m_nativeBuffer);
    if (!cb->m_eglImage) {
        fprintf(stderr, "ColorBuffer: cannot allocate a %dx%d hardware buffer\n", p_width, p_height);
        delete cb;
        return NULL;
    }

    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);

    //
    // create another texture for that colorbuffer for blit
    //
    s_gles2.glGenTextures(1, &cb->m_blitTex);
    s_gles2.glBindTexture(GL_TEXTURE_2D, cb->m_blitTex);
    cb->m_blitEGLImage = nbBackTexture(p_display, cb->m_blitTex, p_width, p_height, format,
                                       (AHardwareBuffer**)&cb->m_blitNativeBuffer);
    cb->m_blitFormat = format;
    cb->m_blitImageId = nbNextImageId();
    if (!cb->m_blitEGLImage) {
        fprintf(stderr, "ColorBuffer: cannot allocate a %dx%d hardware buffer\n", p_width, p_height);
        delete cb;
        return NULL;
    }

    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);

    cb->m_width = p_width;
    cb->m_height = p_height;
    cb->m_internalFormat = texInternalFormat;

    // Nestbox: both images were created with their hardware buffers above.
    (void)has_eglimage_texture_2d;
    // A new buffer starts transparent black, as glTexImage2D with zeroes did.
    if (bindFbo(&cb->m_fbo, cb->m_tex)) {
        GLfloat old[4];
        s_gles2.glGetFloatv(GL_COLOR_CLEAR_VALUE, old);
        GLboolean scissor = s_gles2.glIsEnabled(GL_SCISSOR_TEST);
        s_gles2.glDisable(GL_SCISSOR_TEST);
        s_gles2.glClearColor(0, 0, 0, 0);
        s_gles2.glClear(GL_COLOR_BUFFER_BIT);
        s_gles2.glClearColor(old[0], old[1], old[2], old[3]);
        if (scissor) s_gles2.glEnable(GL_SCISSOR_TEST);
        unbindFbo();
        s_gles2.glFlush();
    }

    cb->m_resizer = new TextureResize(p_width, p_height);

    return cb;
}

ColorBuffer::ColorBuffer(EGLDisplay display, Helper* helper) :
        m_tex(0),
        m_blitTex(0),
        m_eglImage(NULL),
        m_blitEGLImage(NULL),
        m_fbo(0),
        m_internalFormat(0),
        m_display(display),
        m_helper(helper) {}

ColorBuffer::~ColorBuffer() {
    ScopedHelperContext context(m_helper);

    nbImageGone(m_blitImageId);
    if (m_blitEGLImage) {
        s_egl.eglDestroyImageKHR(m_display, m_blitEGLImage);
    }
    if (m_eglImage) {
        s_egl.eglDestroyImageKHR(m_display, m_eglImage);
    }

    if (m_fbo) {
        s_gles2.glDeleteFramebuffers(1, &m_fbo);
    }

    GLuint tex[2] = {m_tex, m_blitTex};
    s_gles2.glDeleteTextures(2, tex);
    if (m_nativeBuffer) AHardwareBuffer_release((AHardwareBuffer*)m_nativeBuffer);
    if (m_blitNativeBuffer) AHardwareBuffer_release((AHardwareBuffer*)m_blitNativeBuffer);

    delete m_resizer;
}

void ColorBuffer::readPixels(int x,
                             int y,
                             int width,
                             int height,
                             GLenum p_format,
                             GLenum p_type,
                             void* pixels) {
    ScopedHelperContext context(m_helper);
    if (!context.isOk()) {
        return;
    }

    if (bindFbo(&m_fbo, m_tex)) {
        if (p_type == GL_UNSIGNED_SHORT_5_6_5 && width > 0 && height > 0) {
            // Nestbox: a driver need not read this format, and the guest
            // wants its rows without a gap. (Android 11 reads a window's old
            // picture before software draws a part of the next: it was
            // black.)
            std::vector<uint8_t> all((size_t)width * height * 4);
            s_gles2.glReadPixels(x, y, width, height, GL_RGBA, GL_UNSIGNED_BYTE, all.data());
            for (size_t i = 0; i < all.size() / 4; i++) {
                const uint8_t* p = &all[i * 4];
                const uint16_t v = (p[0] >> 3) << 11 | (p[1] >> 2) << 5 | p[2] >> 3;
                memcpy((uint8_t*)pixels + i * 2, &v, 2);
            }
        } else {
            s_gles2.glReadPixels(x, y, width, height, p_format, p_type, pixels);
        }
        unbindFbo();
    }
}

void ColorBuffer::subUpdate(int x,
                            int y,
                            int width,
                            int height,
                            GLenum p_format,
                            GLenum p_type,
                            void* pixels) {
    ScopedHelperContext context(m_helper);
    if (!context.isOk()) {
        return;
    }

    s_gles2.glBindTexture(GL_TEXTURE_2D, m_tex);
    s_gles2.glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    s_gles2.glTexSubImage2D(
            GL_TEXTURE_2D, 0, x, y, width, height, p_format, p_type, pixels);
    // Nestbox: on a tile-based GPU a context's drawing stays queued until
    // the context is flushed. Another context (the guest's compositor) is
    // about to sample this texture, so the work must be submitted now.
    if (!nbFencePublish()) s_gles2.glFlush();
}

// Nestbox: where the planes of a YUV buffer are, as the guest's mapper lays
// them out (lockYCbCr), and the size of the whole.
static size_t yuvLayout(int format, int width, int height, size_t* y, size_t* c, size_t* u,
                        size_t* v) {
    if (format == ColorBuffer::kYv12) {
        *y = (width + 15) & ~15;
        *c = (*y / 2 + 15) & ~15;
        *v = *y * height;
        *u = *v + *c * (height / 2);
        return *u + *c * (height / 2);
    }
    *y = width;
    *c = width / 2;
    *u = *y * height;
    *v = *u + *c * (height / 2);
    return *v + *c * (height / 2);
}

void ColorBuffer::updateRaw(GLenum p_format, GLenum p_type, const void* pixels, size_t size) {
    if (!m_yuvFormat) {
        size_t each = p_type == GL_UNSIGNED_SHORT_5_6_5 ? 2
                    : p_type != GL_UNSIGNED_BYTE ? 0
                    : p_format == GL_RGBA ? 4 : p_format == GL_RGB ? 3 : 0;
        if (!each || size < each * m_width * m_height) {
            fprintf(stderr, "ColorBuffer: no update from format %#x type %#x, %zu bytes for %ux%u\n",
                    p_format, p_type, size, m_width, m_height);
            return;
        }
        subUpdate(0, 0, m_width, m_height, each == 2 ? GL_RGB : p_format, p_type,
                  const_cast<void*>(pixels));
        return;
    }
    size_t y, c, u, v;
    if (m_width < 2 || m_height < 2 || size < yuvLayout(m_yuvFormat, m_width, m_height, &y, &c, &u, &v)) {
        return;
    }
    const unsigned char* p = (const unsigned char*)pixels;
    ScopedHelperContext context(m_helper);
    if (!context.isOk() || !bindFbo(&m_fbo, m_tex)) {
        return;
    }
    GLint vport[4] = { 0, };
    s_gles2.glGetIntegerv(GL_VIEWPORT, vport);
    s_gles2.glViewport(0, 0, m_width, m_height);
    const YuvPlanes planes = {p, p + u, p + v, (int)y, (int)c};
    m_helper->getTextureDraw()->drawYuv(m_width, m_height, planes);
    if (!nbFencePublish()) s_gles2.glFlush();
    s_gles2.glViewport(vport[0], vport[1], vport[2], vport[3]);
    unbindFbo();
}

bool ColorBuffer::blitFromCurrentReadBuffer()
{
    RenderThreadInfo *tInfo = RenderThreadInfo::get();
    if (!tInfo->currContext.Ptr()) {
        // no Current context
        return false;
    }

    // Nestbox: glCopyTexSubImage2D refuses (GL_INVALID_OPERATION) to copy
    // a surface into an image with channels or a depth the surface does not
    // have: a 16-bit or an alpha-less guest window stayed black (card E5:
    // Angry Birds, Cut the Rope). m_blitEGLImage is only the copy's
    // intermediate, which the helper context then draws into m_tex, so it
    // takes the read surface's format.
    const bool gl2 = tInfo->currContext->isGL2();

    // A program may swap with a framebuffer object of its own bound; the
    // window's picture is still the one to show, not that object's.
    typedef void (GL_APIENTRY *BindFramebufferOES)(GLenum, GLuint);
    static const BindFramebufferOES bindFramebuffer1 =
            (BindFramebufferOES)gles1_dispatch_get_proc_func("glBindFramebufferOES", NULL);
    typedef void (GL_APIENTRY *ReadBuffer)(GLenum);
    static const ReadBuffer readBuffer =
            (ReadBuffer)gles2_dispatch_get_proc_func("glReadBuffer", NULL);
    const GLenum kReadFramebufferBinding = 0x8CAA, kReadFramebuffer = 0x8CA8;
    const GLenum kDrawFramebuffer = 0x8CA9, kReadBuffer = 0x0C02;
    const GLint kBack = 0x0405;
    const bool gl3 = tInfo->currContext->isGL3() && readBuffer;
    GLint guestFbo = 0, guestReadFbo = 0, guestReadBuffer = kBack;
    if (gl2) {
        s_gles2.glGetIntegerv(GL_FRAMEBUFFER_BINDING, &guestFbo);
        if (gl3) {
            // ES 3 has a framebuffer to read from beside the one to draw to,
            // and a program can turn off reading the window's color.
            s_gles2.glGetIntegerv(kReadFramebufferBinding, &guestReadFbo);
            if (guestReadFbo) s_gles2.glBindFramebuffer(kReadFramebuffer, 0);
            s_gles2.glGetIntegerv(kReadBuffer, &guestReadBuffer);
            if (guestReadBuffer != kBack) readBuffer(kBack);
        }
        if (guestFbo) s_gles2.glBindFramebuffer(gl3 ? kDrawFramebuffer : GL_FRAMEBUFFER, 0);
    } else {
        s_gles1.glGetIntegerv(GL_FRAMEBUFFER_BINDING, &guestFbo);
        if (guestFbo) bindFramebuffer1(GL_FRAMEBUFFER, 0);
    }
    const auto restoreFbo = [&]() {
        // (The read buffer is state of the framebuffer bound for reading.)
        if (guestReadBuffer != kBack) readBuffer(guestReadBuffer);
        if (guestReadFbo) s_gles2.glBindFramebuffer(kReadFramebuffer, guestReadFbo);
        if (!guestFbo) return;
        if (gl2) {
            s_gles2.glBindFramebuffer(gl3 ? kDrawFramebuffer : GL_FRAMEBUFFER, guestFbo);
        } else {
            bindFramebuffer1(GL_FRAMEBUFFER, guestFbo);
        }
    };

    GLint red = 0, alpha = 0;
    if (gl2) {
        s_gles2.glGetIntegerv(GL_RED_BITS, &red);
        s_gles2.glGetIntegerv(GL_ALPHA_BITS, &alpha);
    } else {
        s_gles1.glGetIntegerv(GL_RED_BITS, &red);
        s_gles1.glGetIntegerv(GL_ALPHA_BITS, &alpha);
    }
    const uint32_t want = alpha > 0 ? AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM
                        : (red > 0 && red <= 5) ? AHARDWAREBUFFER_FORMAT_R5G6B5_UNORM
                        : AHARDWAREBUFFER_FORMAT_R8G8B8X8_UNORM;
    // (Copying straight into the color buffer when the formats match would
    // save the helper's draw, but that draw also turns the picture upright:
    // a direct copy showed the guest upside down.)
    if (red > 0 && want != m_blitFormat && !setBlitFormat(want)) {
        restoreFbo();
        return false;
    }

    // Copy the content of the current read surface into m_blitEGLImage,
    // through this context's texture of it (made once, RenderContext::
    // imageTexture: binding an image every frame was a third of the
    // renderer's time).
    GLint currTexBind = 0;
    if (gl2) {
        s_gles2.glGetIntegerv(GL_TEXTURE_BINDING_2D, &currTexBind);
    } else {
        s_gles1.glGetIntegerv(GL_TEXTURE_BINDING_2D, &currTexBind);
    }
    const GLuint tex = tInfo->currContext->imageTexture(m_blitImageId, m_blitEGLImage);
    if (gl2) {
        s_gles2.glBindTexture(GL_TEXTURE_2D, tex);
        s_gles2.glCopyTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, 0, 0, m_width, m_height);
        // Nestbox: submit the copy before another context reads it.
        if (!nbFencePublish()) s_gles2.glFlush();
        s_gles2.glBindTexture(GL_TEXTURE_2D, currTexBind);
    } else {
        s_gles1.glBindTexture(GL_TEXTURE_2D, tex);
        s_gles1.glCopyTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, 0, 0, m_width, m_height);
        if (!nbFencePublish()) s_gles1.glFlush();
        s_gles1.glBindTexture(GL_TEXTURE_2D, currTexBind);
    }
    restoreFbo();

    ScopedHelperContext context(m_helper);
    if (!context.isOk()) {
        return false;
    }

    if (!bindFbo(&m_fbo, m_tex)) {
        return false;
    }

    // Save current viewport and match it to the current colorbuffer size.
    GLint vport[4] = { 0, };
    s_gles2.glGetIntegerv(GL_VIEWPORT, vport);
    s_gles2.glViewport(0, 0, m_width, m_height);

    // render m_blitTex
    m_helper->getTextureDraw()->draw(m_blitTex, 0., 0, 0);
    // Nestbox: on a tile-based GPU a context's drawing stays queued until
    // the context is flushed. Another context (the guest's compositor) is
    // about to sample this texture, so the work must be submitted now.
    if (!nbFencePublish()) s_gles2.glFlush();

    // Restore previous viewport.
    s_gles2.glViewport(vport[0], vport[1], vport[2], vport[3]);
    unbindFbo();

    return true;
}

// Nestbox: a new blit buffer in |format| (see blitFromCurrentReadBuffer),
// made in the helper context, which then gives the caller's context back.
bool ColorBuffer::setBlitFormat(uint32_t format) {
    ScopedHelperContext context(m_helper);
    if (!context.isOk()) {
        return false;
    }
    GLuint tex = 0;
    s_gles2.glGenTextures(1, &tex);
    s_gles2.glBindTexture(GL_TEXTURE_2D, tex);
    AHardwareBuffer* buffer = NULL;
    EGLImageKHR image = nbBackTexture(m_display, tex, m_width, m_height, format, &buffer);
    if (!image) {
        s_gles2.glDeleteTextures(1, &tex);
        return false;
    }
    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    s_gles2.glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    if (m_blitEGLImage) {
        s_egl.eglDestroyImageKHR(m_display, m_blitEGLImage);
    }
    s_gles2.glDeleteTextures(1, &m_blitTex);
    if (m_blitNativeBuffer) AHardwareBuffer_release((AHardwareBuffer*)m_blitNativeBuffer);
    m_blitTex = tex;
    m_blitEGLImage = image;
    m_blitNativeBuffer = buffer;
    nbImageGone(m_blitImageId);
    m_blitImageId = nbNextImageId();
    // The format asked for, also when the GPU gave another (R5G6B5
    // falls back to RGBX): asking again would not help.
    m_blitFormat = format;
    return true;
}

bool ColorBuffer::bindToTexture() {
    if (!m_eglImage) {
        return false;
    }
    RenderThreadInfo *tInfo = RenderThreadInfo::get();
    if (!tInfo->currContext.Ptr()) {
        return false;
    }
    if (tInfo->currContext->isGL2()) {
        s_gles2.glEGLImageTargetTexture2DOES(GL_TEXTURE_2D, m_eglImage);
    }
    else {
        s_gles1.glEGLImageTargetTexture2DOES(GL_TEXTURE_2D, m_eglImage);
    }
    return true;
}

bool ColorBuffer::bindToRenderbuffer() {
    if (!m_eglImage) {
        return false;
    }
    RenderThreadInfo *tInfo = RenderThreadInfo::get();
    if (!tInfo->currContext.Ptr()) {
        return false;
    }
    if (tInfo->currContext->isGL2()) {
        s_gles2.glEGLImageTargetRenderbufferStorageOES(GL_RENDERBUFFER_OES, m_eglImage);
    }
    else {
        s_gles1.glEGLImageTargetRenderbufferStorageOES(GL_RENDERBUFFER_OES, m_eglImage);
    }
    return true;
}

bool ColorBuffer::post(float rotation, float dx, float dy) {
    // NOTE: Do not call m_helper->setupContext() here!
    return m_helper->getTextureDraw()->draw(m_resizer->update(m_tex), rotation, dx, dy);
}

void ColorBuffer::readback(unsigned char* img) {
    ScopedHelperContext context(m_helper);
    if (!context.isOk()) {
        return;
    }
    if (bindFbo(&m_fbo, m_tex)) {
        s_gles2.glReadPixels(
                0, 0, m_width, m_height, GL_RGBA, GL_UNSIGNED_BYTE, img);
        unbindFbo();
    }
}
