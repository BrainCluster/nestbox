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
#include <GLES2/gl2.h>
#include <GLES2/gl2ext.h>

#include <ctype.h>
#include <string.h>
#include <string>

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

void GLESv2Decoder::guardDrawArrays(GLenum mode, GLint first, GLsizei count) {
    GLESv2Decoder* ctx = tDecoder;
    const uint64_t vertices = first >= 0 && count > 0 ? (uint64_t)first + count : 0;
    ctx->guarded(vertices, [&] { ctx->m_drawArrays(mode, first, count); });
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

// Indices from the stream, |datalen| bytes.
void GLESv2Decoder::drawElements(GLenum mode, GLsizei count, GLenum type, const void* data, GLuint datalen) {
    const uint64_t each = type == GL_UNSIGNED_BYTE ? 1 : type == GL_UNSIGNED_SHORT ? 2 : 4;
    if (count > 0 && (!data || datalen < count * each)) return;
    uint64_t vertices = 0;
    if (count > 0 && m_contextData && m_contextData->hasClientArrays()) {
        vertices = GLDecoderContextData::verticesOf(data, count, type);
    }
    guarded(vertices, [&] { glDrawElements(mode, count, type, data); });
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
}

void GLESv2Decoder::cappedGetFloatv(GLenum pname, GLfloat* params) {
    tDecoder->m_getFloatv(pname, params);
    if (pname == GL_MAX_VERTEX_ATTRIBS && *params > kMaxVertexAttribs) *params = kMaxVertexAttribs;
}

template <class Draw>
void GLESv2Decoder::guarded(uint64_t vertices, Draw draw) {
    const uint64_t missing = m_contextData ? m_contextData->missingArrays(vertices) : 0;
    for (uint64_t m = missing; m; m &= m - 1) m_disableArray(__builtin_ctzll(m));
    draw();
    for (uint64_t m = missing; m; m &= m - 1) m_enableArray(__builtin_ctzll(m));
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
    glGetFloatv = cappedGetFloatv;
    m_genVertexArrays = glGenVertexArraysOES;
    m_bindVertexArray = glBindVertexArrayOES;
    m_deleteVertexArrays = glDeleteVertexArraysOES;
    m_isVertexArray = glIsVertexArrayOES;
    glGenVertexArraysOES = glGenVertexArrays = genVertexArrays;
    glBindVertexArrayOES = glBindVertexArray = guardBindVertexArray;
    glDeleteVertexArraysOES = glDeleteVertexArrays = guardDeleteVertexArrays;
    glIsVertexArrayOES = glIsVertexArray = isVertexArray;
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
        ctx->m_contextData->storePointerData(indx, data, datalen);
        ctx->m_contextData->setClientArray(indx, GLDecoderContextData::elementBytes(size, type), datalen);
        // note - the stride of the data is always zero when it comes out of the codec.
        // See gl2.attrib for the packing function call.
        ctx->glVertexAttribPointer(indx, size, type, normalized, 0, ctx->m_contextData->pointerData(indx));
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
    // Without an index buffer the offset would be an address.
    GLint buffer = 0;
    ctx->glGetIntegerv(GL_ELEMENT_ARRAY_BUFFER_BINDING, &buffer);
    if (!buffer) return;
    ctx->guarded(0, [&] { ctx->glDrawElements(mode, count, type, SafePointerFromUInt(offset)); });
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
