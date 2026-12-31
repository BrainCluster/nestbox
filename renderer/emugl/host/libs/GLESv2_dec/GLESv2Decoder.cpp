/*
* Copyright 2011 The Android Open Source Project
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

#include "GLESv2Decoder.h"

#include <EGL/egl.h>
#include <GLES3/gl31.h>
#include <GLES2/gl2ext.h>

#include <ctype.h>
#include <string.h>
#include <atomic>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>

static inline void* SafePointerFromUInt(GLuint value) {
  return (void*)(uintptr_t)value;
}

GLESv2Decoder::GLESv2Decoder()
{
    m_contextData = NULL;
    m_GL2library = NULL;
}

GLESv2Decoder::~GLESv2Decoder()
{
    delete m_GL2library;
}

void *GLESv2Decoder::s_getProc(const char *name, void *userData)
{
    GLESv2Decoder *ctx = (GLESv2Decoder *) userData;

    if (ctx == NULL || ctx->m_GL2library == NULL) {
        return NULL;
    }

    void *func = NULL;
#ifdef USE_EGL_GETPROCADDRESS
    func = (void *) eglGetProcAddress(name);
#endif
    if (func == NULL) {
        func = (void *) ctx->m_GL2library->findSymbol(name);
    }
    return func;
}

// Nestbox: the decoder of this thread, for the calls that carry no |self|.
static thread_local GLESv2Decoder* tDecoder = nullptr;

template <class Draw>
void GLESv2Decoder::guarded(uint64_t vertices, uint64_t instances, Draw draw) {
    const uint64_t missing = m_contextData ? m_contextData->missingArrays(vertices, instances) : 0;
    for (uint64_t m = missing; m; m &= m - 1) m_disableArray(__builtin_ctzll(m));
    draw();
    for (uint64_t m = missing; m; m &= m - 1) m_enableArray(__builtin_ctzll(m));
}

void GLESv2Decoder::guardDrawArrays(GLenum mode, GLint first, GLsizei count) {
    GLESv2Decoder* ctx = tDecoder;
    const uint64_t vertices = first >= 0 && count > 0 ? (uint64_t)first + count : 0;
    ctx->guarded(vertices, 1, [&] { ctx->m_drawArrays(mode, first, count); });
}

void GLESv2Decoder::guardDeleteBuffers(GLsizei n, const GLuint* names) {
    GLESv2Decoder* ctx = tDecoder;
    if (ctx->m_contextData) {
        for (GLsizei i = 0; i < n; i++) ctx->m_contextData->deleteBuffer(names[i]);
    }
    ctx->m_deleteBuffers(n, names);
}

// The array at |loc| is in the buffer object bound now.
// (A description the driver refuses leaves the array what it had before,
// which may be nothing.)
void GLESv2Decoder::bufferArray(unsigned loc, GLint size, GLenum type, GLsizei stride) {
    GLint buffer = 0;
    if (GLDecoderContextData::elementBytes(size, type) && stride >= 0)
    glGetIntegerv(GL_ARRAY_BUFFER_BINDING, &buffer);
    if (m_contextData) m_contextData->setBufferArray(loc, buffer);
}

// Gives the array at |loc| its data from the stream; |point| makes the
// driver's pointer call. With a vertex array object bound, GLES 3 refuses
// pointers to memory, where the OES extension on GLES 2 took them; the guest's
// library sends such arrays for either. (Chromium has them, for Android 11's
// WebView: the driver had no pointer at all then, and crashed in the draw.)
// So the data goes into a buffer object of ours.
template <class Point>
void GLESv2Decoder::clientArray(GLuint loc, GLint size, GLenum type, void* data, GLuint datalen, Point point) {
    m_contextData->setClientArray(loc, GLDecoderContextData::elementBytes(size, type), datalen);
    if (!m_contextData->hasVertexArray()) {
        m_contextData->storePointerData(loc, data, datalen);
        point(m_contextData->pointerData(loc));
        return;
    }
    // Like RenderContext's nextOwnTexture: a name no program counts to.
    static std::atomic<GLuint> next(0x6e630000);
    GLuint& own = m_contextData->ownBuffer(loc);
    if (!own) own = next++;
    GLint bound = 0;
    m_getIntegerv(GL_ARRAY_BUFFER_BINDING, &bound);
    glBindBuffer(GL_ARRAY_BUFFER, own);
    glBufferData(GL_ARRAY_BUFFER, datalen, data, GL_STREAM_DRAW);
    point(nullptr);
    glBindBuffer(GL_ARRAY_BUFFER, bound);
}

// A draw with indices from the stream, |datalen| bytes.
template <class Draw>
void GLESv2Decoder::guardedIndices(GLsizei count, GLenum type, const void* data, GLuint datalen,
                                   uint64_t instances, Draw draw) {
    const uint64_t each = type == GL_UNSIGNED_BYTE ? 1 : type == GL_UNSIGNED_SHORT ? 2 : 4;
    if (count > 0 && (!data || datalen < count * each)) return;
    uint64_t vertices = 0;
    if (count > 0 && m_contextData && m_contextData->hasClientArrays()) {
        vertices = GLDecoderContextData::verticesOf(data, count, type);
    }
    guarded(vertices, instances, draw);
}

// A draw with indices in a buffer object: without one the offset would be an
// address.
template <class Draw>
void GLESv2Decoder::guardedOffset(uint64_t instances, Draw draw) {
    if (hasBuffer(GL_ELEMENT_ARRAY_BUFFER_BINDING)) guarded(0, instances, draw);
}

void GLESv2Decoder::drawElements(GLenum mode, GLsizei count, GLenum type, const void* data, GLuint datalen) {
    guardedIndices(count, type, data, datalen, 1, [&] { glDrawElements(mode, count, type, data); });
}

void GLESv2Decoder::guardEnableArray(GLuint index) {
    if (tDecoder->m_contextData) tDecoder->m_contextData->enableArray(index, true);
    tDecoder->m_enableArray(index);
}

void GLESv2Decoder::guardDisableArray(GLuint index) {
    if (tDecoder->m_contextData) tDecoder->m_contextData->enableArray(index, false);
    tDecoder->m_disableArray(index);
}

// Vertex array objects: GL_OES_vertex_array_object of the host, for the
// extension's calls and for OpenGL ES 3's, which the guest's library also
// sends from an OpenGL ES 2 context. Without the extension there are none.
void GLESv2Decoder::genVertexArrays(GLsizei n, GLuint* arrays) {
    for (GLsizei i = 0; i < n; i++) arrays[i] = 0;
    if (tDecoder->m_genVertexArrays) tDecoder->m_genVertexArrays(n, arrays);
}

void GLESv2Decoder::guardBindVertexArray(GLuint array) {
    if (!tDecoder->m_bindVertexArray) return;
    tDecoder->m_bindVertexArray(array);
    if (tDecoder->m_contextData) tDecoder->m_contextData->bindVertexArray(array);
}

void GLESv2Decoder::guardDeleteVertexArrays(GLsizei n, const GLuint* arrays) {
    if (!tDecoder->m_deleteVertexArrays) return;
    if (tDecoder->m_contextData) {
        for (GLsizei i = 0; i < n; i++) tDecoder->m_contextData->deleteVertexArray(arrays[i]);
    }
    tDecoder->m_deleteVertexArrays(n, arrays);
}

GLboolean GLESv2Decoder::isVertexArray(GLuint array) {
    return tDecoder->m_isVertexArray ? tDecoder->m_isVertexArray(array) : GL_FALSE;
}

// The guest's library keeps 16 vertex arrays (CODEC_MAX_VERTEX_ATTRIBUTES).
// Up to Android 11 it takes this limit from here, and with a GPU's 32 it
// let programs switch off arrays 16 to 31, past the end of its own list:
// the guest's Skia does so, and its heap was damaged.
static const GLint kMaxVertexAttribs = 16;

void GLESv2Decoder::cappedGetIntegerv(GLenum pname, GLint* params) {
    tDecoder->m_getIntegerv(pname, params);
    if (pname == GL_MAX_VERTEX_ATTRIBS && *params > kMaxVertexAttribs) *params = kMaxVertexAttribs;
    if (pname == GL_NUM_PROGRAM_BINARY_FORMATS) *params = 0;
}

// Program binaries: this driver has no format for them, which GLES 3 allows.
// The guest's library (Android 9 to 13) does not learn that a program became
// linked by glProgramBinary, and then refuses to look up its variables: a
// program that kept its shaders this way drew nothing from its second start.
void GLESv2Decoder::getProgramiv(GLuint program, GLenum pname, GLint* params) {
    tDecoder->m_getProgramiv(program, pname, params);
    if (pname == GL_PROGRAM_BINARY_LENGTH) *params = 0;
}

void GLESv2Decoder::refuseProgramBinary(GLuint program, GLenum, const void* binary, GLsizei length) {
    // No driver has format 0: GL_INVALID_ENUM, and the program is not linked.
    if (tDecoder->m_programBinary) tDecoder->m_programBinary(program, 0, binary, length);
}

void GLESv2Decoder::noProgramBinary(GLuint, GLsizei, GLsizei* length, GLenum* format, void*) {
    if (length) *length = 0;
    if (format) *format = 0;
}

void GLESv2Decoder::cappedGetFloatv(GLenum pname, GLfloat* params) {
    tDecoder->m_getFloatv(pname, params);
    if (pname == GL_MAX_VERTEX_ATTRIBS && *params > kMaxVertexAttribs) *params = kMaxVertexAttribs;
}

int GLESv2Decoder::initGL(get_proc_func_t getProcFunc, void *getProcFuncData)
{
    this->initDispatchByName(getProcFunc, getProcFuncData);

    glGetCompressedTextureFormats = s_glGetCompressedTextureFormats;
    glVertexAttribPointerData = s_glVertexAttribPointerData;
    glVertexAttribPointerOffset = s_glVertexAttribPointerOffset;

    glDrawElementsOffset = s_glDrawElementsOffset;
    glDrawElementsData = s_glDrawElementsData;
    glShaderString = s_glShaderString;
    glFinishRoundTrip = s_glFinishRoundTrip;

    tDecoder = this;
    m_drawArrays = glDrawArrays;
    m_deleteBuffers = glDeleteBuffers;
    m_enableArray = glEnableVertexAttribArray;
    m_disableArray = glDisableVertexAttribArray;
    glDrawArrays = guardDrawArrays;
    glDeleteBuffers = guardDeleteBuffers;
    glEnableVertexAttribArray = guardEnableArray;
    glDisableVertexAttribArray = guardDisableArray;
    m_getIntegerv = glGetIntegerv;
    m_getFloatv = glGetFloatv;
    glGetIntegerv = cappedGetIntegerv;
    m_getProgramiv = glGetProgramiv;
    m_programBinary = glProgramBinary;
    glGetProgramiv = getProgramiv;
    glProgramBinary = refuseProgramBinary;
    glProgramBinaryOES = refuseProgramBinary;
    glGetProgramBinary = noProgramBinary;
    glGetProgramBinaryOES = noProgramBinary;
    glGetFloatv = cappedGetFloatv;
    m_genVertexArrays = glGenVertexArraysOES;
    m_bindVertexArray = glBindVertexArrayOES;
    m_deleteVertexArrays = glDeleteVertexArraysOES;
    m_isVertexArray = glIsVertexArrayOES;
    glGenVertexArraysOES = glGenVertexArrays = genVertexArrays;
    glBindVertexArrayOES = glBindVertexArray = guardBindVertexArray;
    glDeleteVertexArraysOES = glDeleteVertexArrays = guardDeleteVertexArrays;
    glIsVertexArrayOES = glIsVertexArray = isVertexArray;
    initES3();
    return 0;

}

int GLESv2Decoder::s_glFinishRoundTrip(void *self)
{
    GLESv2Decoder *ctx = (GLESv2Decoder *)self;
    ctx->glFinish();
    return 0;
}

void GLESv2Decoder::s_glGetCompressedTextureFormats(void *self, int count, GLint *formats)
{
    GLESv2Decoder *ctx = (GLESv2Decoder *) self;

    int nFormats;
    ctx->glGetIntegerv(GL_NUM_COMPRESSED_TEXTURE_FORMATS, &nFormats);
    if (nFormats > count) {
        fprintf(stderr, "%s: GetCompressedTextureFormats: The requested number of formats does not match the number that is reported by OpenGL\n", __FUNCTION__);
    } else {
        ctx->glGetIntegerv(GL_COMPRESSED_TEXTURE_FORMATS, formats);
    }
}

void GLESv2Decoder::s_glVertexAttribPointerData(void *self, GLuint indx, GLint size, GLenum type,
                                             GLboolean normalized, GLsizei stride,  void * data, GLuint datalen)
{
    GLESv2Decoder *ctx = (GLESv2Decoder *) self;
    if (ctx->m_contextData != NULL) {
        // note - the stride of the data is always zero when it comes out of the codec.
        // See gl2.attrib for the packing function call.
        ctx->clientArray(indx, size, type, data, datalen, [&](const void* pointer) {
            ctx->glVertexAttribPointer(indx, size, type, normalized, 0, pointer);
        });
    }
}

void GLESv2Decoder::s_glVertexAttribPointerOffset(void *self, GLuint indx, GLint size, GLenum type,
                                               GLboolean normalized, GLsizei stride,  GLuint data)
{
    GLESv2Decoder *ctx = (GLESv2Decoder *) self;
    ctx->bufferArray(indx, size, type, stride);
    ctx->glVertexAttribPointer(indx, size, type, normalized, stride, SafePointerFromUInt(data));
}


void GLESv2Decoder::s_glDrawElementsData(void *self, GLenum mode, GLsizei count, GLenum type, void * data, GLuint datalen)
{
    GLESv2Decoder *ctx = (GLESv2Decoder *)self;
    ctx->drawElements(mode, count, type, data, datalen);
}


void GLESv2Decoder::s_glDrawElementsOffset(void *self, GLenum mode, GLsizei count, GLenum type, GLuint offset)
{
    GLESv2Decoder *ctx = (GLESv2Decoder *)self;
    ctx->guardedOffset(1, [&] { ctx->glDrawElements(mode, count, type, SafePointerFromUInt(offset)); });
}

void GLESv2Decoder::s_glShaderString(void *self, GLuint shader, const GLchar* string, GLsizei len)
{
    GLESv2Decoder *ctx = (GLESv2Decoder *)self;
    // Nestbox: the guest's encoder turns external samplers into 2D ones
    // (it binds external textures as 2D textures here) and deletes the
    // shader's "#extension GL_OES_EGL_image_external" line, but it rewrites
    // only declarations followed by a name. Android 11's Skia also writes
    // "precision mediump samplerExternalOES;", which then reached the
    // driver without its extension and failed to compile: hardware bitmaps
    // (the launcher's icons) were not drawn. Rewrite what is left the same
    // way; a second precision statement for sampler2D is allowed.
    static const char kExternal[] = "samplerExternalOES";
    static const char kSampler2D[] = "sampler2D         ";
    static_assert(sizeof(kExternal) == sizeof(kSampler2D), "same length");
    if (string && strstr(string, kExternal)) {
        std::string src(string);
        auto ident = [](char ch) { return isalnum((unsigned char)ch) || ch == '_'; };
        for (size_t at = src.find(kExternal); at != std::string::npos;
             at = src.find(kExternal, at + 1)) {
            size_t end = at + sizeof(kExternal) - 1;
            if ((at > 0 && ident(src[at - 1])) || (end < src.size() && ident(src[end]))) {
                continue;
            }
            src.replace(at, sizeof(kExternal) - 1, kSampler2D);
        }
        const GLchar* s = src.c_str();
        ctx->glShaderSource(shader, 1, &s, NULL);
        return;
    }
    ctx->glShaderSource(shader, 1, &string, NULL);
}

// ---------------------------------------------------------------------------
// Nestbox: OpenGL ES 3. Most calls go straight to the driver; here are those
// whose arguments travel in another form, after the emulator's decoder
// (emu-31-release), with the guards that the ES 2 calls have.

bool GLESv2Decoder::hasBuffer(GLenum binding) {
    GLint buffer = 0;
    tDecoder->m_getIntegerv(binding, &buffer);
    return buffer != 0;
}

void GLESv2Decoder::guardDivisor(GLuint index, GLuint divisor) {
    if (tDecoder->m_contextData) tDecoder->m_contextData->setDivisor(index, divisor);
    tDecoder->m_divisor(index, divisor);
}

void GLESv2Decoder::guardAttribBinding(GLuint index, GLuint binding) {
    if (tDecoder->m_contextData) tDecoder->m_contextData->setBinding(index, binding);
    tDecoder->m_attribBinding(index, binding);
}

void GLESv2Decoder::guardBindVertexBuffer(GLuint binding, GLuint buffer, GLintptr offset, GLintptr stride) {
    if (tDecoder->m_contextData) tDecoder->m_contextData->setBindingBuffer(binding, buffer);
    tDecoder->m_bindVertexBuffer(binding, buffer, offset, stride);
}

void GLESv2Decoder::guardDrawArraysInstanced(GLenum mode, GLint first, GLsizei count, GLsizei instances) {
    GLESv2Decoder* ctx = tDecoder;
    const uint64_t vertices = first >= 0 && count > 0 ? (uint64_t)first + count : 0;
    ctx->guarded(vertices, instances > 0 ? instances : 0,
                 [&] { ctx->m_drawArraysInstanced(mode, first, count, instances); });
}

// Sync objects: the driver's are pointers, and a 32-bit guest keeps 32 bits
// of what it is told. They are valid in every context that shares with the
// one that made them, so there is one list for all.
static std::mutex sSyncLock;
static std::unordered_map<uint64_t, GLsync> sSyncs;
static uint64_t sNextSync = 0;

GLsync GLESv2Decoder::syncOf(uint64_t handle) {
    std::lock_guard<std::mutex> guard(sSyncLock);
    auto s = sSyncs.find(handle);
    return s == sSyncs.end() ? nullptr : s->second;
}

// Names that came as "one;two;three;".
static std::vector<std::string> unpackNames(GLsizei count, const char* packed, GLsizei len) {
    std::vector<std::string> names;
    const char* end = packed + (len > 0 ? len : 0);
    while (packed && packed < end && (GLsizei)names.size() < count) {
        const char* stop = (const char*)memchr(packed, ';', end - packed);
        if (!stop) stop = end;
        names.emplace_back(packed, stop);
        packed = stop + 1;
    }
    names.resize(count > 0 ? count : 0);
    return names;
}

static std::vector<const GLchar*> pointersTo(const std::vector<std::string>& names) {
    std::vector<const GLchar*> p;
    for (const std::string& n : names) p.push_back(n.c_str());
    return p;
}

void GLESv2Decoder::initES3() {
    m_divisor = glVertexAttribDivisor;
    m_attribBinding = glVertexAttribBinding;
    m_bindVertexBuffer = glBindVertexBuffer;
    m_drawArraysInstanced = glDrawArraysInstanced;
    glVertexAttribDivisor = guardDivisor;
    glVertexAttribBinding = guardAttribBinding;
    glBindVertexBuffer = guardBindVertexBuffer;
    glDrawArraysInstanced = guardDrawArraysInstanced;

#define CTX GLESv2Decoder* ctx = (GLESv2Decoder*)self
    // The guest maps a buffer into memory of its own: its content comes from
    // here when it reads, and goes back when it unmaps or flushes.
    glMapBufferRangeAEMU = [](void* self, GLenum target, GLintptr offset, GLsizeiptr length, GLbitfield access,
                              void* mapped) {
        CTX;
        if (!mapped || length <= 0) return;
        const bool discards = access & (GL_MAP_INVALIDATE_RANGE_BIT | GL_MAP_INVALIDATE_BUFFER_BIT);
        void* gpu = nullptr;
        if ((access & GL_MAP_READ_BIT) || ((access & GL_MAP_WRITE_BIT) && !discards)) {
            // Only read here, whatever the guest does with it later.
            gpu = ctx->glMapBufferRange(target, offset, length, GL_MAP_READ_BIT);
        }
        if (gpu) {
            memcpy(mapped, gpu, length);
            ctx->glUnmapBuffer(target);
        } else {
            memset(mapped, 0, length);
        }
    };
    static const auto store = [](GLESv2Decoder* ctx, GLenum target, GLintptr offset, GLsizeiptr length,
                                 GLbitfield access, const void* data) -> GLboolean {
        // The rest of the range is as it was: only what is written now may
        // be thrown away before.
        access = GL_MAP_WRITE_BIT | GL_MAP_INVALIDATE_RANGE_BIT | (access & GL_MAP_UNSYNCHRONIZED_BIT);
        void* gpu = ctx->glMapBufferRange(target, offset, length, access);
        if (!gpu) return GL_FALSE;
        memcpy(gpu, data, length);
        return ctx->glUnmapBuffer(target);
    };
    glUnmapBufferAEMU = [](void* self, GLenum target, GLintptr offset, GLsizeiptr length, GLbitfield access,
                           void* data, GLboolean* res) {
        CTX;
        *res = GL_TRUE;
        if ((access & GL_MAP_WRITE_BIT) && data && length > 0) *res = store(ctx, target, offset, length, access, data);
    };
    glUnmapBufferAsyncAEMU = [](void* self, GLenum target, GLintptr offset, GLsizeiptr length, GLbitfield access,
                                void* data, GLboolean*) {
        CTX;
        if ((access & GL_MAP_WRITE_BIT) && data && length > 0) store(ctx, target, offset, length, access, data);
    };
    glFlushMappedBufferRangeAEMU = glFlushMappedBufferRangeAEMU2 =
            [](void* self, GLenum target, GLintptr offset, GLsizeiptr length, GLbitfield access, void* data) {
        CTX;
        if (data && length > 0) store(ctx, target, offset, length, access, data);
    };
    glBufferDataSyncAEMU = [](void* self, GLenum target, GLsizeiptr size, const GLvoid* data,
                              GLenum usage) -> GLboolean {
        CTX;
        ctx->glBufferData(target, size, data, usage);
        return GL_TRUE;
    };

    // Pictures from and into pixel buffer objects. Without a bound buffer the
    // offset would be an address.
#define UNPACK if (!hasBuffer(GL_PIXEL_UNPACK_BUFFER_BINDING)) return
    glReadPixelsOffsetAEMU = [](void* self, GLint x, GLint y, GLsizei w, GLsizei h, GLenum format, GLenum type,
                                GLuint offset) {
        CTX;
        if (!hasBuffer(GL_PIXEL_PACK_BUFFER_BINDING)) return;
        ctx->glReadPixels(x, y, w, h, format, type, SafePointerFromUInt(offset));
    };
    glCompressedTexImage2DOffsetAEMU = [](void* self, GLenum target, GLint level, GLenum internal, GLsizei w,
                                          GLsizei h, GLint border, GLsizei size, GLuint offset) {
        CTX; UNPACK;
        ctx->glCompressedTexImage2D(target, level, internal, w, h, border, size, SafePointerFromUInt(offset));
    };
    glCompressedTexSubImage2DOffsetAEMU = [](void* self, GLenum target, GLint level, GLint x, GLint y, GLsizei w,
                                             GLsizei h, GLenum format, GLsizei size, GLuint offset) {
        CTX; UNPACK;
        ctx->glCompressedTexSubImage2D(target, level, x, y, w, h, format, size, SafePointerFromUInt(offset));
    };
    glTexImage2DOffsetAEMU = [](void* self, GLenum target, GLint level, GLint internal, GLsizei w, GLsizei h,
                                GLint border, GLenum format, GLenum type, GLuint offset) {
        CTX; UNPACK;
        ctx->glTexImage2D(target, level, internal, w, h, border, format, type, SafePointerFromUInt(offset));
    };
    glTexSubImage2DOffsetAEMU = [](void* self, GLenum target, GLint level, GLint x, GLint y, GLsizei w, GLsizei h,
                                   GLenum format, GLenum type, GLuint offset) {
        CTX; UNPACK;
        ctx->glTexSubImage2D(target, level, x, y, w, h, format, type, SafePointerFromUInt(offset));
    };
    glTexImage3DOffsetAEMU = [](void* self, GLenum target, GLint level, GLint internal, GLsizei w, GLsizei h,
                                GLsizei d, GLint border, GLenum format, GLenum type, GLuint offset) {
        CTX; UNPACK;
        ctx->glTexImage3D(target, level, internal, w, h, d, border, format, type, SafePointerFromUInt(offset));
    };
    glTexSubImage3DOffsetAEMU = [](void* self, GLenum target, GLint level, GLint x, GLint y, GLint z, GLsizei w,
                                   GLsizei h, GLsizei d, GLenum format, GLenum type, GLuint offset) {
        CTX; UNPACK;
        ctx->glTexSubImage3D(target, level, x, y, z, w, h, d, format, type, SafePointerFromUInt(offset));
    };
    glCompressedTexImage3DOffsetAEMU = [](void* self, GLenum target, GLint level, GLenum internal, GLsizei w,
                                          GLsizei h, GLsizei d, GLint border, GLsizei size, GLuint offset) {
        CTX; UNPACK;
        ctx->glCompressedTexImage3D(target, level, internal, w, h, d, border, size, SafePointerFromUInt(offset));
    };
    glCompressedTexSubImage3DOffsetAEMU = [](void* self, GLenum target, GLint level, GLint x, GLint y, GLint z,
                                             GLsizei w, GLsizei h, GLsizei d, GLenum format, GLsizei size,
                                             GLuint offset) {
        CTX; UNPACK;
        ctx->glCompressedTexSubImage3D(target, level, x, y, z, w, h, d, format, size, SafePointerFromUInt(offset));
    };
#undef UNPACK

    // Lists of names, in one string.
    glGetUniformIndicesAEMU = [](void* self, GLuint program, GLsizei count, const GLchar* packed, GLsizei len,
                                 GLuint* indices) {
        CTX;
        const std::vector<std::string> names = unpackNames(count, packed, len);
        ctx->glGetUniformIndices(program, count, pointersTo(names).data(), indices);
    };
    glTransformFeedbackVaryingsAEMU = [](void* self, GLuint program, GLsizei count, const char* packed, GLuint len,
                                         GLenum mode) {
        CTX;
        const std::vector<std::string> names = unpackNames(count, packed, len);
        ctx->glTransformFeedbackVaryings(program, count, pointersTo(names).data(), mode);
    };
    glCreateShaderProgramvAEMU = [](void* self, GLenum type, GLsizei, const char* source, GLuint len) -> GLuint {
        CTX;
        const std::string text(source ? source : "", source ? strnlen(source, len) : 0);
        const char* s = text.c_str();
        return ctx->glCreateShaderProgramv(type, 1, &s);
    };

    // Vertex arrays of integers.
    glVertexAttribIPointerDataAEMU = [](void* self, GLuint index, GLint size, GLenum type, GLsizei, void* data,
                                        GLuint datalen) {
        CTX;
        if (!ctx->m_contextData) return;
        // (The encoder has packed the values.)
        ctx->clientArray(index, size, type, data, datalen, [&](const void* pointer) {
            ctx->glVertexAttribIPointer(index, size, type, 0, pointer);
        });
    };
    glVertexAttribIPointerOffsetAEMU = [](void* self, GLuint index, GLint size, GLenum type, GLsizei stride,
                                          GLuint offset) {
        CTX;
        ctx->bufferArray(index, size, type, stride);
        ctx->glVertexAttribIPointer(index, size, type, stride, SafePointerFromUInt(offset));
    };

    // Draws.
    glDrawElementsInstancedDataAEMU = [](void* self, GLenum mode, GLsizei count, GLenum type, const void* indices,
                                         GLsizei instances, GLsizei datalen) {
        CTX;
        ctx->guardedIndices(count, type, indices, datalen, instances > 0 ? instances : 0,
                            [&] { ctx->glDrawElementsInstanced(mode, count, type, indices, instances); });
    };
    glDrawElementsInstancedOffsetAEMU = [](void* self, GLenum mode, GLsizei count, GLenum type, GLuint offset,
                                           GLsizei instances) {
        CTX;
        ctx->guardedOffset(instances > 0 ? instances : 0, [&] {
            ctx->glDrawElementsInstanced(mode, count, type, SafePointerFromUInt(offset), instances);
        });
    };
    glDrawRangeElementsDataAEMU = [](void* self, GLenum mode, GLuint start, GLuint end, GLsizei count, GLenum type,
                                     const void* indices, GLsizei datalen) {
        CTX;
        ctx->guardedIndices(count, type, indices, datalen, 1,
                            [&] { ctx->glDrawRangeElements(mode, start, end, count, type, indices); });
    };
    glDrawRangeElementsOffsetAEMU = [](void* self, GLenum mode, GLuint start, GLuint end, GLsizei count,
                                       GLenum type, GLuint offset) {
        CTX;
        ctx->guardedOffset(1, [&] {
            ctx->glDrawRangeElements(mode, start, end, count, type, SafePointerFromUInt(offset));
        });
    };
    // The counts of these are in a buffer the GPU reads: arrays without a
    // buffer of their own can never be known to be long enough.
    glDrawArraysIndirectOffsetAEMU = [](void* self, GLenum mode, GLuint offset) {
        CTX;
        if (!hasBuffer(GL_DRAW_INDIRECT_BUFFER_BINDING)) return;
        ctx->guarded(UINT64_MAX, UINT64_MAX >> 1, [&] { ctx->glDrawArraysIndirect(mode, SafePointerFromUInt(offset)); });
    };
    glDrawElementsIndirectOffsetAEMU = [](void* self, GLenum mode, GLenum type, GLuint offset) {
        CTX;
        if (!hasBuffer(GL_DRAW_INDIRECT_BUFFER_BINDING) || !hasBuffer(GL_ELEMENT_ARRAY_BUFFER_BINDING)) return;
        ctx->guarded(UINT64_MAX, UINT64_MAX >> 1,
                     [&] { ctx->glDrawElementsIndirect(mode, type, SafePointerFromUInt(offset)); });
    };
    // OpenGL ES has no indirect draws from the program's memory.
    glDrawArraysIndirectDataAEMU = [](void*, GLenum, const void*, GLuint) {};
    glDrawElementsIndirectDataAEMU = [](void*, GLenum, GLenum, const void*, GLuint) {};

    // Sync objects.
    glFenceSyncAEMU = [](void* self, GLenum condition, GLbitfield flags) -> uint64_t {
        CTX;
        const GLsync sync = ctx->glFenceSync(condition, flags);
        if (!sync) return 0;
        std::lock_guard<std::mutex> guard(sSyncLock);
        do {
            sNextSync = (sNextSync + 1) & 0x7fffffff;
        } while (!sNextSync || sSyncs.count(sNextSync));
        sSyncs[sNextSync] = sync;
        return sNextSync;
    };
    glClientWaitSyncAEMU = [](void* self, uint64_t handle, GLbitfield flags, GLuint64 timeout) -> GLenum {
        CTX;
        const GLsync sync = syncOf(handle);
        return sync ? ctx->glClientWaitSync(sync, flags, timeout) : GL_WAIT_FAILED;
    };
    glWaitSyncAEMU = [](void* self, uint64_t handle, GLbitfield flags, GLuint64 timeout) {
        CTX;
        if (const GLsync sync = syncOf(handle)) ctx->glWaitSync(sync, flags, timeout);
    };
    glDeleteSyncAEMU = [](void* self, uint64_t handle) {
        CTX;
        const GLsync sync = syncOf(handle);
        if (!sync) return;
        ctx->glDeleteSync(sync);
        std::lock_guard<std::mutex> guard(sSyncLock);
        sSyncs.erase(handle);
    };
    glIsSyncAEMU = [](void* self, uint64_t handle) -> GLboolean {
        CTX;
        const GLsync sync = syncOf(handle);
        return sync ? ctx->glIsSync(sync) : GL_FALSE;
    };
    glGetSyncivAEMU = [](void* self, uint64_t handle, GLenum name, GLsizei size, GLsizei* length, GLint* values) {
        CTX;
        if (length) *length = 0;
        if (const GLsync sync = syncOf(handle)) ctx->glGetSynciv(sync, name, size, length, values);
    };

    // An extension that is not offered; guests that ask anyway get "fine".
    glGetGraphicsResetStatusEXT = []() -> GLenum { return GL_NO_ERROR; };
    // Shared memory, and draws that are not drawn: only for guests told that
    // the renderer has them.
    glMapBufferRangeDMA = [](void*, GLenum, GLintptr, GLsizeiptr, GLbitfield, uint64_t) {};
    glUnmapBufferDMA = [](void*, GLenum, GLintptr, GLsizeiptr, GLbitfield, uint64_t, GLboolean* res) { *res = GL_FALSE; };
    glMapBufferRangeDirect = [](void*, GLenum, GLintptr, GLsizeiptr, GLbitfield, uint64_t) -> uint64_t { return 0; };
    glUnmapBufferDirect = [](void*, GLenum, GLintptr, GLsizeiptr, GLbitfield, uint64_t, uint64_t, GLboolean* res) {
        *res = GL_FALSE;
    };
    glFlushMappedBufferRangeDirect = [](void*, GLenum, GLintptr, GLsizeiptr, GLbitfield) {};
    glDrawArraysNullAEMU = [](GLenum, GLint, GLsizei) {};
    glDrawElementsOffsetNullAEMU = [](void*, GLenum, GLsizei, GLenum, GLuint) {};
    glDrawElementsDataNullAEMU = [](void*, GLenum, GLsizei, GLenum, void*, GLuint) {};
#undef CTX
}
