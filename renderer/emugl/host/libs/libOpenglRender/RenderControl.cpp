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
#include "RenderControl.h"

// Nestbox: counts posted frames in the guest framebuffer's trailer
// (renderer/nb/nb_render.cpp).
extern "C" void nb_frame_posted(void);
// Nestbox: whether the guest's library answers glGetError itself.
extern "C" bool nb_no_host_errors(void);
// Nestbox: whether the guest is offered GLES 3.
extern "C" bool nb_gles3(void);

#include "DispatchTables.h"
#include "FbConfig.h"
#include "FrameBuffer.h"
#include "RenderThreadInfo.h"
#include "ChecksumCalculatorThreadInfo.h"

#include "OpenGLESDispatch/EGLDispatch.h"

static const GLint rendererVersion = 1;

static GLint rcGetRendererVersion()
{
    return rendererVersion;
}

static EGLint rcGetEGLVersion(EGLint* major, EGLint* minor)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return EGL_FALSE;
    }
    *major = (EGLint)fb->getCaps().eglMajor;
    *minor = (EGLint)fb->getCaps().eglMinor;

    return EGL_TRUE;
}

static EGLint rcQueryEGLString(EGLenum name, void* buffer, EGLint bufferSize)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return 0;
    }

    const char *str = s_egl.eglQueryString(fb->getDisplay(), name);
    if (!str) {
        return 0;
    }
    // Nestbox: the guest's EGL library advertises whatever it finds here
    // and also knows. The host is a real Android driver with sync fences
    // and more, none of which this protocol carries: with
    // EGL_ANDROID_native_fence_sync visible, the guest's compositor fails
    // to create a fence for every buffer it releases and never shows a
    // window's second frame. Offer what the emulator's own EGL offered.
    if (name == EGL_EXTENSIONS) {
        str = "EGL_KHR_image_base EGL_KHR_gl_texture_2D_image ";
    } else if (name == EGL_VERSION) {
        str = "1.4";
    }

    int len = strlen(str) + 1;
    if (!buffer || len > bufferSize) {
        return -len;
    }

    strcpy((char *)buffer, str);
    return len;
}

// Nestbox: the feature with which Android 11's guest and later read YUV
// buffers with rcReadColorBufferYUV. Without it their mapper reads RGBA into
// a buffer for RGB, and their codec service crashed.
static const char kYuvCache[] = "ANDROID_EMU_YUV_Cache ";

// Nestbox: with this feature the guest's library answers glGetError without
// asking here. Only Android 9 is told of it (display-input.md section 9.5).
static const char kNoHostError[] = "ANDROID_EMU_gles_no_host_error ";

// Nestbox: with this feature the guest's library offers GLES 3 and makes
// every GLES 2 context a GLES 3 one, as phones do. Only guests whose library
// has the GLES 3 commands are told (display-input.md section 9.8).
static const char kGles3[] = "ANDROID_EMU_gles_max_version_3_0 ";

static EGLint rcGetGLString(EGLenum name, void* buffer, EGLint bufferSize)
{
    RenderThreadInfo *tInfo = RenderThreadInfo::get();
    const char *str = NULL;
    int len = 0;
    if (tInfo && tInfo->currContext.Ptr()) {
        if (tInfo->currContext->isGL2()) {
            str = (const char *)s_gles2.glGetString(name);
        }
        else {
            str = (const char *)s_gles1.glGetString(name);
        }
        // Nestbox: the host is a real GLES driver, usually ES 3.2. The guest
        // learns only what the protocol carries for its context: Android's
        // UI renderer switches to ES 3 features (pixel buffer objects, R8
        // textures) as soon as the version string says 3, and draws nothing
        // if they do not work.
        const bool gl3 = tInfo->currContext->isGL3();
        static __thread char filtered[2048];
        if (str && name == GL_VERSION) {
            str = gl3 ? "OpenGL ES 3.0"
                : tInfo->currContext->isGL2() ? "OpenGL ES 2.0" : "OpenGL ES-CM 1.1";
        } else if (str && gl3 && name == GL_SHADING_LANGUAGE_VERSION) {
            str = "OpenGL ES GLSL ES 3.00";
        } else if (str && name == GL_EXTENSIONS) {
            static const char* const kAllowed[] = {
                "GL_OES_EGL_image", "GL_OES_EGL_image_external", "GL_OES_depth24",
                "GL_OES_depth32", "GL_OES_element_index_uint", "GL_OES_texture_float",
                "GL_OES_texture_float_linear", "GL_OES_compressed_ETC1_RGB8_texture",
                "GL_OES_depth_texture", "GL_OES_texture_half_float",
                "GL_OES_texture_half_float_linear", "GL_OES_packed_depth_stencil",
                "GL_OES_vertex_half_float", "GL_OES_texture_npot", "GL_OES_rgb8_rgba8",
                "GL_OES_standard_derivatives", "GL_OES_framebuffer_object",
                "GL_OES_compressed_paletted_texture", "GL_OES_point_size_array",
                "GL_OES_point_sprite", "GL_OES_blend_subtract", "GL_OES_blend_func_separate",
                "GL_OES_blend_equation_separate", "GL_OES_stencil_wrap",
                "GL_OES_texture_mirrored_repeat", "GL_OES_draw_texture",
                "GL_OES_matrix_palette", "GL_OES_byte_coordinates", "GL_OES_fixed_point",
                "GL_OES_single_precision", "GL_OES_read_format", "GL_OES_texture_cube_map",
                "GL_OES_texture_env_crossbar", "GL_OES_query_matrix", "GL_OES_stencil8",
                "GL_OES_matrix_get", "GL_EXT_texture_format_BGRA8888",
            };
            // Extensions of ES 3 contexts that need no commands of their own.
            static const char* const kAllowed3[] = {
                "GL_EXT_color_buffer_float", "GL_EXT_color_buffer_half_float",
                "GL_EXT_texture_filter_anisotropic", "GL_KHR_texture_compression_astc_ldr",
                "GL_OES_EGL_image_external_essl3",
            };
            const size_t plain = sizeof(kAllowed) / sizeof(kAllowed[0]);
            const size_t all = plain + (gl3 ? sizeof(kAllowed3) / sizeof(kAllowed3[0]) : 0);
            size_t used = 0;
            filtered[0] = 0;
            const char* p = str;
            while (*p) {
                while (*p == ' ') p++;
                const char* end = strchr(p, ' ');
                size_t n = end ? (size_t)(end - p) : strlen(p);
                for (size_t k = 0; k < all; k++) {
                    const char* ext = k < plain ? kAllowed[k] : kAllowed3[k - plain];
                    if (strlen(ext) == n && !strncmp(ext, p, n) &&
                        used + n + 2 < sizeof(filtered)) {
                        memcpy(filtered + used, p, n);
                        used += n;
                        filtered[used++] = ' ';
                        filtered[used] = 0;
                    }
                }
                p += n;
            }
            str = filtered;
        }
        if (str) {
            len = strlen(str) + 1;
        }
    }

    // We add the maximum supported GL protocol number into GL_EXTENSIONS
    const char* glProtocolStr = NULL;
    const char* noHostError = nb_no_host_errors() ? kNoHostError : "";
    const char* gles3 = nb_gles3() ? kGles3 : "";
    if (name == GL_EXTENSIONS) {
        glProtocolStr = ChecksumCalculatorThreadInfo::getMaxVersionString();
        if (len==0) len = 1; // the last byte
        len += strlen(glProtocolStr) + 1 + strlen(kYuvCache) + strlen(noHostError) +
               strlen(gles3);
    }

    if (!buffer || len > bufferSize) {
        return -len;
    }

    if (name == GL_EXTENSIONS) {
        snprintf((char *)buffer, bufferSize, "%s%s %s%s%s", str ? str : "", glProtocolStr, kYuvCache,
                 noHostError, gles3);
    } else if (str) {
        strcpy((char *)buffer, str);
    } else {
        if (bufferSize >= 1) {
            ((char*)buffer)[0] = '\0';
        }
        len = 0;
    }
    return len;
}

static EGLint rcGetNumConfigs(uint32_t* p_numAttribs)
{
    int numConfigs = 0, numAttribs = 0;

    FrameBuffer::getFB()->getConfigs()->getPackInfo(&numConfigs, &numAttribs);
    if (p_numAttribs) {
        *p_numAttribs = static_cast<uint32_t>(numAttribs);
    }
    return numConfigs;
}

static EGLint rcGetConfigs(uint32_t bufSize, GLuint* buffer)
{
    GLuint bufferSize = (GLuint)bufSize;
    return FrameBuffer::getFB()->getConfigs()->packConfigs(bufferSize, buffer);
}

static EGLint rcChooseConfig(EGLint *attribs,
                             uint32_t attribs_size,
                             uint32_t *configs,
                             uint32_t configs_size)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb || attribs_size==0) {
        return 0;
    }

    return fb->getConfigs()->chooseConfig(
            attribs, (EGLint*)configs, (EGLint)configs_size);
}

static EGLint rcGetFBParam(EGLint param)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return 0;
    }

    EGLint ret = 0;

    switch(param) {
        case FB_WIDTH:
            ret = fb->getWidth();
            break;
        case FB_HEIGHT:
            ret = fb->getHeight();
            break;
        case FB_XDPI:
            // Nestbox: the guest derives its screen density from this
            // when no density property is set. Matches the software
            // framebuffer (nb-shim/src/fbdev.rs).
            ret = 320;
            break;
        case FB_YDPI:
            // Nestbox: the guest derives its screen density from this
            // when no density property is set. Matches the software
            // framebuffer (nb-shim/src/fbdev.rs).
            ret = 320;
            break;
        case FB_FPS:
            ret = 60;
            break;
        case FB_MIN_SWAP_INTERVAL:
            ret = 1; // XXX: should be implemented
            break;
        case FB_MAX_SWAP_INTERVAL:
            ret = 1; // XXX: should be implemented
            break;
        default:
            break;
    }

    return ret;
}

static uint32_t rcCreateContext(uint32_t config,
                                uint32_t share, uint32_t glVersion)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return 0;
    }

    // To make it consistent with the guest, create GLES2 context when GL
    // version==2 or 3
    // Nestbox: a GLES 3 context if the guest was offered GLES 3 (4 is what
    // it asks for with 3.1 or later).
    HandleType ret = fb->createRenderContext(config, share, glVersion >= 2 && glVersion <= 4,
                                             glVersion >= 3 && nb_gles3());
    if (!ret) {
        ERR("rcCreateContext(config %u, share %#x, GLES %u) failed\n",
            config, share, glVersion);
    }
    return ret;
}

static void rcDestroyContext(uint32_t context)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return;
    }

    fb->DestroyRenderContext(context);
}

static uint32_t rcCreateWindowSurface(uint32_t config,
                                      uint32_t width, uint32_t height)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return 0;
    }

    return fb->createWindowSurface(config, width, height);
}

static void rcDestroyWindowSurface(uint32_t windowSurface)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return;
    }

    fb->DestroyWindowSurface( windowSurface );
}

static uint32_t rcCreateColorBuffer(uint32_t width,
                                    uint32_t height, GLenum internalFormat)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return 0;
    }

    return fb->createColorBuffer(width, height, internalFormat);
}

static int rcOpenColorBuffer2(uint32_t colorbuffer)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return -1;
    }
    return fb->openColorBuffer( colorbuffer );
}

// Deprecated, kept for compatibility with old system images only.
// Use rcOpenColorBuffer2 instead.
static void rcOpenColorBuffer(uint32_t colorbuffer)
{
    (void) rcOpenColorBuffer2(colorbuffer);
}

static void rcCloseColorBuffer(uint32_t colorbuffer)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return;
    }
    fb->closeColorBuffer( colorbuffer );
}

static int rcFlushWindowColorBuffer(uint32_t windowSurface)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return -1;
    }
    if (!fb->flushWindowSurfaceColorBuffer(windowSurface)) {
        return -1;
    }
    return 0;
}

static void rcSetWindowColorBuffer(uint32_t windowSurface,
                                   uint32_t colorBuffer)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return;
    }
    fb->setWindowSurfaceColorBuffer(windowSurface, colorBuffer);
}

static EGLint rcMakeCurrent(uint32_t context,
                            uint32_t drawSurf, uint32_t readSurf)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return EGL_FALSE;
    }

    bool ret = fb->bindContext(context, drawSurf, readSurf);

    return (ret ? EGL_TRUE : EGL_FALSE);
}

static void rcFBPost(uint32_t colorBuffer)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return;
    }

    fb->post(colorBuffer);
    nb_frame_posted();
}

static void rcFBSetSwapInterval(EGLint interval)
{
   // XXX: TBD - should be implemented
}

static void rcBindTexture(uint32_t colorBuffer)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return;
    }

    fb->bindColorBufferToTexture(colorBuffer);
}

static void rcBindRenderbuffer(uint32_t colorBuffer)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return;
    }

    fb->bindColorBufferToRenderbuffer(colorBuffer);
}

static EGLint rcColorBufferCacheFlush(uint32_t colorBuffer,
                                      EGLint postCount, int forRead)
{
   // XXX: TBD - should be implemented
   return 0;
}

static void rcReadColorBuffer(uint32_t colorBuffer,
                              GLint x, GLint y,
                              GLint width, GLint height,
                              GLenum format, GLenum type, void* pixels)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return;
    }

    fb->readColorBuffer(colorBuffer, x, y, width, height, format, type, pixels);
}

static int rcUpdateColorBuffer(uint32_t colorBuffer,
                                GLint x, GLint y,
                                GLint width, GLint height,
                                GLenum format, GLenum type, void* pixels)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return -1;
    }

    // Nestbox: a buffer as it is in the guest's memory, from Android 11 to
    // 13's rcUpdateColorBufferDMA (see there): |width| bytes, with the
    // pixels' format and type in |x| and |y|.
    if (format == GL_LUMINANCE && type == GL_UNSIGNED_BYTE && height == 1 && y >= GL_BYTE) {
        fb->updateColorBufferRaw(colorBuffer, (GLenum)x, (GLenum)y, pixels, (size_t)width);
        return 0;
    }
    // Nestbox: Android 11's mapper names a 16-bit buffer so.
    if (format == GL_RGB565) format = GL_RGB;

    fb->updateColorBuffer(colorBuffer, x, y, width, height, format, type, pixels);
    return 0;
}

static uint32_t rcCreateClientImage(uint32_t context, EGLenum target, GLuint buffer)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return 0;
    }

    return fb->createClientImage(context, target, buffer);
}

static int rcDestroyClientImage(uint32_t image)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return 0;
    }

    return fb->destroyClientImage(image);
}

static void rcSelectChecksumCalculator(uint32_t protocol, uint32_t reserved) {
    ChecksumCalculatorThreadInfo::setVersion(protocol);
}

// Nestbox: the calls a later protocol added (opcodes 10029 to 10035, from
// emu-2.4), for Android 11's guest libraries (card E11). A call the decoder
// does not know stops it, and the guest then waits for its answer forever.
// Fence sync and DMA are only used when the host offers them
// (ANDROID_EMU_native_sync_v2, ANDROID_EMU_dma_v1), which this one does not.

static void rcCreateSyncKHR(EGLenum type, EGLint* attribs, uint32_t num_attribs,
                            int destroy_when_signaled, uint64_t* glsync_out,
                            uint64_t* syncthread_out)
{
    *glsync_out = 0;
    *syncthread_out = 0;
}

static EGLint rcClientWaitSyncKHR(uint64_t sync, EGLint flags, uint64_t timeout)
{
    return EGL_CONDITION_SATISFIED_KHR;
}

static void rcFlushWindowColorBufferAsync(uint32_t windowSurface)
{
    rcFlushWindowColorBuffer(windowSurface);
}

static int rcDestroySyncKHR(uint64_t sync)
{
    return 0;
}

static void rcSetPuid(uint64_t puid)
{
}

// The guest sends a guest physical address instead of the pixels, which
// this renderer cannot read. nb-run patches the guest's function to send
// the same bytes with rcUpdateColorBuffer.
static int rcUpdateColorBufferDMA(uint32_t colorbuffer, GLint x, GLint y,
                                  GLint width, GLint height, GLenum format,
                                  GLenum type, void* pixels, uint32_t pixels_size)
{
    static bool said;
    if (!said) {
        said = true;
        fprintf(stderr, "rcUpdateColorBufferDMA: not supported\n");
    }
    return -1;
}

// Android 11's gralloc: GL_RGB is an RGBX_8888 buffer here (older guests
// meant RGB565, which this one asks for as GL_RGB565); |frameworkFormat|
// tells the YUV ones, which are GL_RGBA too.
static uint32_t rcCreateColorBufferDMA(uint32_t width, uint32_t height,
                                       GLenum internalFormat, int frameworkFormat)
{
    FrameBuffer *fb = FrameBuffer::getFB();
    if (!fb) {
        return 0;
    }
    if (internalFormat == GL_RGB) {
        internalFormat = GL_RGBA;
    }
    if (frameworkFormat != ColorBuffer::kYv12 && frameworkFormat != ColorBuffer::kYuv420p) {
        frameworkFormat = 0;
    }
    return fb->createColorBuffer(width, height, internalFormat, frameworkFormat);
}

// Nestbox: the calls of the newer protocol (opcodes 10036 to 10067), which
// Android 13's guest uses whether or not the host advertises their
// features: its composer creates the primary display with
// rcCreateDisplayById and rcSetDisplayPoseDpi at start, and waited forever
// for the answer of a host that did not know them (card E11). There is one
// display, the primary (id 0); host composition, multi-display, Vulkan and
// guest-physical (DMA) buffers are not supported. The asynchronous forms
// do what their synchronous ones do.
static void rcWaitSyncKHR(uint64_t sync, EGLint flags) {
    (void)rcClientWaitSyncKHR(sync, flags, ~0ULL);
}
static GLint rcCompose(uint32_t, void*) { return -1; }
static int rcCreateDisplay(uint32_t* displayId) {
    if (displayId) *displayId = 0;
    return -1;
}
static int rcDestroyDisplay(uint32_t displayId) { return displayId == 0 ? 0 : -1; }
static int rcSetDisplayColorBuffer(uint32_t, uint32_t) { return -1; }
static int rcGetDisplayColorBuffer(uint32_t, uint32_t* colorBuffer) {
    if (colorBuffer) *colorBuffer = 0;
    return -1;
}
static int rcGetColorBufferDisplay(uint32_t, uint32_t* displayId) {
    if (displayId) *displayId = 0;
    return -1;
}
static int rcGetDisplayPose(uint32_t displayId, GLint* x, GLint* y, uint32_t* w, uint32_t* h) {
    if (x) *x = 0;
    if (y) *y = 0;
    if (w) *w = displayId == 0 ? (uint32_t)rcGetFBParam(FB_WIDTH) : 0;
    if (h) *h = displayId == 0 ? (uint32_t)rcGetFBParam(FB_HEIGHT) : 0;
    return displayId == 0 ? 0 : -1;
}
static int rcSetDisplayPose(uint32_t displayId, GLint, GLint, uint32_t, uint32_t) {
    return displayId == 0 ? 0 : -1;
}
static GLint rcSetColorBufferVulkanMode(uint32_t, uint32_t) { return 0; }
// Not reached: nb-run patches the guest's function away. What the buffer
// holds is in the guest's own memory.
static void rcReadColorBufferYUV(uint32_t, GLint, GLint, GLint, GLint, void* pixels,
                                 uint32_t pixels_size) {
    memset(pixels, 0, pixels_size);
}
static int rcIsSyncSignaled(uint64_t) { return 1; }
static void rcCreateColorBufferWithHandle(uint32_t, uint32_t, GLenum, uint32_t) {}
static uint32_t rcCreateBuffer(uint32_t) { return 0; }
static void rcCloseBuffer(uint32_t) {}
static GLint rcSetColorBufferVulkanMode2(uint32_t, uint32_t, uint32_t) { return 0; }
static int rcMapGpaToBufferHandle(uint32_t, uint64_t) { return -1; }
static uint32_t rcCreateBuffer2(uint64_t, uint32_t) { return 0; }
static int rcMapGpaToBufferHandle2(uint32_t, uint64_t, uint64_t) { return -1; }
static void rcFlushWindowColorBufferAsyncWithFrameNumber(uint32_t windowSurface, uint32_t) {
    rcFlushWindowColorBufferAsync(windowSurface);
}
static void rcSetTracingForPuid(uint64_t, uint32_t, uint64_t) {}
static void rcMakeCurrentAsync(uint32_t context, uint32_t drawSurf, uint32_t readSurf) {
    (void)rcMakeCurrent(context, drawSurf, readSurf);
}
static void rcComposeAsync(uint32_t, void*) {}
static void rcDestroySyncKHRAsync(uint64_t sync) { (void)rcDestroySyncKHR(sync); }
static GLint rcComposeWithoutPost(uint32_t, void*) { return -1; }
static void rcComposeAsyncWithoutPost(uint32_t, void*) {}
static int rcCreateDisplayById(uint32_t displayId) { return displayId == 0 ? 0 : -1; }
static int rcSetDisplayPoseDpi(uint32_t displayId, GLint, GLint, uint32_t, uint32_t, uint32_t) {
    return displayId == 0 ? 0 : -1;
}
static int rcReadColorBufferDMA(uint32_t, GLint, GLint, GLint, GLint, GLenum, GLenum, void*,
                                uint32_t) {
    return -1;
}
static int rcGetFBDisplayConfigsCount() { return 1; }
static int rcGetFBDisplayConfigsParam(int configId, EGLint param) {
    return configId == 0 ? rcGetFBParam(param) : -1;
}
static int rcGetFBDisplayActiveConfig() { return 0; }

// Android 14. The name of the guest's program, which nothing here needs, and
// the extensions of the renderer itself, which rcGetGLString gives along with
// the context's.
static void rcSetProcessMetadata(void*, void*, uint32_t) {}
static int rcGetHostExtensionsString(uint32_t bufferSize, void* buffer)
{
    char text[512];
    const int len = snprintf(text, sizeof(text), "%s %s%s%s",
                             ChecksumCalculatorThreadInfo::getMaxVersionString(), kYuvCache,
                             nb_no_host_errors() ? kNoHostError : "",
                             nb_gles3() ? kGles3 : "") + 1;
    if (!buffer || (uint32_t)len > bufferSize) return -len;
    memcpy(buffer, text, len);
    return len;
}

void initRenderControlContext(renderControl_decoder_context_t *dec)
{
    dec->rcGetRendererVersion = rcGetRendererVersion;
    dec->rcGetEGLVersion = rcGetEGLVersion;
    dec->rcQueryEGLString = rcQueryEGLString;
    dec->rcGetGLString = rcGetGLString;
    dec->rcGetNumConfigs = rcGetNumConfigs;
    dec->rcGetConfigs = rcGetConfigs;
    dec->rcChooseConfig = rcChooseConfig;
    dec->rcGetFBParam = rcGetFBParam;
    dec->rcCreateContext = rcCreateContext;
    dec->rcDestroyContext = rcDestroyContext;
    dec->rcCreateWindowSurface = rcCreateWindowSurface;
    dec->rcDestroyWindowSurface = rcDestroyWindowSurface;
    dec->rcCreateColorBuffer = rcCreateColorBuffer;
    dec->rcOpenColorBuffer = rcOpenColorBuffer;
    dec->rcCloseColorBuffer = rcCloseColorBuffer;
    dec->rcSetWindowColorBuffer = rcSetWindowColorBuffer;
    dec->rcFlushWindowColorBuffer = rcFlushWindowColorBuffer;
    dec->rcMakeCurrent = rcMakeCurrent;
    dec->rcFBPost = rcFBPost;
    dec->rcFBSetSwapInterval = rcFBSetSwapInterval;
    dec->rcBindTexture = rcBindTexture;
    dec->rcBindRenderbuffer = rcBindRenderbuffer;
    dec->rcColorBufferCacheFlush = rcColorBufferCacheFlush;
    dec->rcReadColorBuffer = rcReadColorBuffer;
    dec->rcUpdateColorBuffer = rcUpdateColorBuffer;
    dec->rcOpenColorBuffer2 = rcOpenColorBuffer2;
    dec->rcCreateClientImage = rcCreateClientImage;
    dec->rcDestroyClientImage = rcDestroyClientImage;
    dec->rcSelectChecksumCalculator = rcSelectChecksumCalculator;
    dec->rcCreateSyncKHR = rcCreateSyncKHR;
    dec->rcClientWaitSyncKHR = rcClientWaitSyncKHR;
    dec->rcFlushWindowColorBufferAsync = rcFlushWindowColorBufferAsync;
    dec->rcDestroySyncKHR = rcDestroySyncKHR;
    dec->rcSetPuid = rcSetPuid;
    dec->rcUpdateColorBufferDMA = rcUpdateColorBufferDMA;
    dec->rcCreateColorBufferDMA = rcCreateColorBufferDMA;
    dec->rcWaitSyncKHR = rcWaitSyncKHR;
    dec->rcCompose = rcCompose;
    dec->rcCreateDisplay = rcCreateDisplay;
    dec->rcDestroyDisplay = rcDestroyDisplay;
    dec->rcSetDisplayColorBuffer = rcSetDisplayColorBuffer;
    dec->rcGetDisplayColorBuffer = rcGetDisplayColorBuffer;
    dec->rcGetColorBufferDisplay = rcGetColorBufferDisplay;
    dec->rcGetDisplayPose = rcGetDisplayPose;
    dec->rcSetDisplayPose = rcSetDisplayPose;
    dec->rcSetColorBufferVulkanMode = rcSetColorBufferVulkanMode;
    dec->rcReadColorBufferYUV = rcReadColorBufferYUV;
    dec->rcIsSyncSignaled = rcIsSyncSignaled;
    dec->rcCreateColorBufferWithHandle = rcCreateColorBufferWithHandle;
    dec->rcCreateBuffer = rcCreateBuffer;
    dec->rcCloseBuffer = rcCloseBuffer;
    dec->rcSetColorBufferVulkanMode2 = rcSetColorBufferVulkanMode2;
    dec->rcMapGpaToBufferHandle = rcMapGpaToBufferHandle;
    dec->rcCreateBuffer2 = rcCreateBuffer2;
    dec->rcMapGpaToBufferHandle2 = rcMapGpaToBufferHandle2;
    dec->rcFlushWindowColorBufferAsyncWithFrameNumber = rcFlushWindowColorBufferAsyncWithFrameNumber;
    dec->rcSetTracingForPuid = rcSetTracingForPuid;
    dec->rcMakeCurrentAsync = rcMakeCurrentAsync;
    dec->rcComposeAsync = rcComposeAsync;
    dec->rcDestroySyncKHRAsync = rcDestroySyncKHRAsync;
    dec->rcComposeWithoutPost = rcComposeWithoutPost;
    dec->rcComposeAsyncWithoutPost = rcComposeAsyncWithoutPost;
    dec->rcCreateDisplayById = rcCreateDisplayById;
    dec->rcSetDisplayPoseDpi = rcSetDisplayPoseDpi;
    dec->rcReadColorBufferDMA = rcReadColorBufferDMA;
    dec->rcGetFBDisplayConfigsCount = rcGetFBDisplayConfigsCount;
    dec->rcGetFBDisplayConfigsParam = rcGetFBDisplayConfigsParam;
    dec->rcGetFBDisplayActiveConfig = rcGetFBDisplayActiveConfig;
    dec->rcSetProcessMetadata = rcSetProcessMetadata;
    dec->rcGetHostExtensionsString = rcGetHostExtensionsString;
}
