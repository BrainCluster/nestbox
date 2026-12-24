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
#include "GLESv1Decoder.h"

#include <EGL/egl.h>
#include <GLES/gl.h>
#include <GLES/glext.h>

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static inline void* SafePointerFromUInt(GLuint value) {
  return (void*)(uintptr_t)value;
}

GLESv1Decoder::GLESv1Decoder()
{
    m_contextData = NULL;
    m_glesDso = NULL;
}

GLESv1Decoder::~GLESv1Decoder()
{
    if (m_glesDso != NULL) {
        delete m_glesDso;
    }
}


// Nestbox: the decoder of this thread, for the calls that carry no |self|.
static thread_local GLESv1Decoder* tDecoder = nullptr;

void GLESv1Decoder::guardDrawArrays(GLenum mode, GLint first, GLsizei count) {
    GLESv1Decoder* ctx = tDecoder;
    const uint64_t vertices = first >= 0 && count > 0 ? (uint64_t)first + count : 0;
    ctx->guarded(vertices, [&] { ctx->m_drawArrays(mode, first, count); });
}

void GLESv1Decoder::guardDeleteBuffers(GLsizei n, const GLuint* names) {
    GLESv1Decoder* ctx = tDecoder;
    if (ctx->m_contextData) {
        for (GLsizei i = 0; i < n; i++) ctx->m_contextData->deleteBuffer(names[i]);
    }
    ctx->m_deleteBuffers(n, names);
}

// Bytes of one element, 0 for a description the driver refuses: it then keeps
// what the array had before, which may be nothing.
static size_t elementOf(unsigned loc, GLint size, GLenum type) {
    bool ok = type == GL_FIXED || type == GL_FLOAT;
    switch (loc) {
        case GLDecoderContextData::COLOR_LOCATION: ok = size == 4 && (ok || type == GL_UNSIGNED_BYTE); break;
        case GLDecoderContextData::MATRIXINDEX_LOCATION: ok = type == GL_UNSIGNED_BYTE; break;
        case GLDecoderContextData::POINTSIZE_LOCATION:
        case GLDecoderContextData::WEIGHT_LOCATION: break;
        case GLDecoderContextData::NORMAL_LOCATION: ok = ok || type == GL_BYTE || type == GL_SHORT; break;
        default: ok = size >= 2 && (ok || type == GL_BYTE || type == GL_SHORT); break;
    }
    return ok ? GLDecoderContextData::elementBytes(size, type) : 0;
}

// The array at |loc| is in the buffer object bound now.
void GLESv1Decoder::bufferArray(unsigned loc, GLint size, GLenum type, GLsizei stride) {
    GLint buffer = 0;
    if (elementOf(loc, size, type) && stride >= 0)
    glGetIntegerv(GL_ARRAY_BUFFER_BINDING, &buffer);
    if (m_contextData) m_contextData->setBufferArray(loc, buffer);
}

// Indices from the stream, |datalen| bytes.
void GLESv1Decoder::drawElements(GLenum mode, GLsizei count, GLenum type, const void* data, GLuint datalen) {
    const uint64_t each = type == GL_UNSIGNED_BYTE ? 1 : type == GL_UNSIGNED_SHORT ? 2 : 4;
    if (count > 0 && (!data || datalen < count * each)) return;
    uint64_t vertices = 0;
    if (count > 0 && m_contextData && m_contextData->hasClientArrays()) {
        vertices = GLDecoderContextData::verticesOf(data, count, type);
    }
    guarded(vertices, [&] { glDrawElements(mode, count, type, data); });
}

void GLESv1Decoder::clientArray(unsigned loc, GLint size, GLenum type, GLuint datalen) {
    m_contextData->setClientArray(loc, elementOf(loc, size, type), datalen);
}

// The array glEnableClientState means by |array|; -1: none.
static int locationOf(GLenum array, unsigned unit) {
    switch (array) {
        case GL_VERTEX_ARRAY: return GLDecoderContextData::VERTEX_LOCATION;
        case GL_NORMAL_ARRAY: return GLDecoderContextData::NORMAL_LOCATION;
        case GL_COLOR_ARRAY: return GLDecoderContextData::COLOR_LOCATION;
        case GL_POINT_SIZE_ARRAY_OES: return GLDecoderContextData::POINTSIZE_LOCATION;
        case GL_TEXTURE_COORD_ARRAY: return GLDecoderContextData::TEXCOORD0_LOCATION + unit;
        case GL_MATRIX_INDEX_ARRAY_OES: return GLDecoderContextData::MATRIXINDEX_LOCATION;
        case GL_WEIGHT_ARRAY_OES: return GLDecoderContextData::WEIGHT_LOCATION;
        default: return -1;
    }
}

void GLESv1Decoder::guardEnableClientState(GLenum array) {
    GLDecoderContextData* data = tDecoder->m_contextData;
    const int loc = data ? locationOf(array, data->clientUnit) : -1;
    if (loc >= 0) data->enableArray(loc, true);
    tDecoder->m_enableClientState(array);
}

void GLESv1Decoder::guardDisableClientState(GLenum array) {
    GLDecoderContextData* data = tDecoder->m_contextData;
    const int loc = data ? locationOf(array, data->clientUnit) : -1;
    if (loc >= 0) data->enableArray(loc, false);
    tDecoder->m_disableClientState(array);
}

void GLESv1Decoder::guardClientActiveTexture(GLenum texture) {
    const unsigned unit = texture - GL_TEXTURE0;
    if (tDecoder->m_contextData && unit < 8) tDecoder->m_contextData->clientUnit = unit;
    tDecoder->m_clientActiveTexture(texture);
}

// Enables or disables an array in the driver only.
void GLESv1Decoder::setArray(unsigned loc, bool on) {
    GLenum array = 0;
    switch (loc) {
        case GLDecoderContextData::NORMAL_LOCATION: array = GL_NORMAL_ARRAY; break;
        case GLDecoderContextData::COLOR_LOCATION: array = GL_COLOR_ARRAY; break;
        case GLDecoderContextData::POINTSIZE_LOCATION: array = GL_POINT_SIZE_ARRAY_OES; break;
        case GLDecoderContextData::MATRIXINDEX_LOCATION: array = GL_MATRIX_INDEX_ARRAY_OES; break;
        case GLDecoderContextData::WEIGHT_LOCATION: array = GL_WEIGHT_ARRAY_OES; break;
        default: array = GL_TEXTURE_COORD_ARRAY; break;
    }
    const bool unit = array == GL_TEXTURE_COORD_ARRAY;
    if (unit) m_clientActiveTexture(GL_TEXTURE0 + loc - GLDecoderContextData::TEXCOORD0_LOCATION);
    if (on) m_enableClientState(array); else m_disableClientState(array);
    if (unit) m_clientActiveTexture(GL_TEXTURE0 + m_contextData->clientUnit);
}

template <class Draw>
void GLESv1Decoder::guarded(uint64_t vertices, Draw draw) {
    const uint64_t missing = m_contextData ? m_contextData->missingArrays(vertices) : 0;
    if (missing & (1u << GLDecoderContextData::VERTEX_LOCATION)) return;
    for (uint64_t m = missing; m; m &= m - 1) setArray(__builtin_ctzll(m), false);
    draw();
    for (uint64_t m = missing; m; m &= m - 1) setArray(__builtin_ctzll(m), true);
}

int GLESv1Decoder::initGL(get_proc_func_t getProcFunc, void *getProcFuncData)
{
    this->initDispatchByName(getProcFunc, getProcFuncData);

    glGetCompressedTextureFormats = s_glGetCompressedTextureFormats;
    glVertexPointerOffset = s_glVertexPointerOffset;
    glColorPointerOffset = s_glColorPointerOffset;
    glNormalPointerOffset = s_glNormalPointerOffset;
    glTexCoordPointerOffset = s_glTexCoordPointerOffset;
    glPointSizePointerOffset = s_glPointSizePointerOffset;
    glWeightPointerOffset = s_glWeightPointerOffset;
    glMatrixIndexPointerOffset = s_glMatrixIndexPointerOffset;

    glVertexPointerData = s_glVertexPointerData;
    glColorPointerData = s_glColorPointerData;
    glNormalPointerData = s_glNormalPointerData;
    glTexCoordPointerData = s_glTexCoordPointerData;
    glPointSizePointerData = s_glPointSizePointerData;
    glWeightPointerData = s_glWeightPointerData;
    glMatrixIndexPointerData = s_glMatrixIndexPointerData;

    glDrawElementsOffset = s_glDrawElementsOffset;
    glDrawElementsData = s_glDrawElementsData;
    glFinishRoundTrip = s_glFinishRoundTrip;

    tDecoder = this;
    m_drawArrays = glDrawArrays;
    m_deleteBuffers = glDeleteBuffers;
    m_enableClientState = glEnableClientState;
    m_disableClientState = glDisableClientState;
    m_clientActiveTexture = glClientActiveTexture;
    glDrawArrays = guardDrawArrays;
    glDeleteBuffers = guardDeleteBuffers;
    glEnableClientState = guardEnableClientState;
    glDisableClientState = guardDisableClientState;
    glClientActiveTexture = guardClientActiveTexture;

    return 0;
}

int GLESv1Decoder::s_glFinishRoundTrip(void *self)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    ctx->glFinish();
    return 0;
}

void GLESv1Decoder::s_glVertexPointerOffset(void *self, GLint size, GLenum type, GLsizei stride, GLuint offset)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    ctx->bufferArray(GLDecoderContextData::VERTEX_LOCATION, size, type, stride);
    ctx->glVertexPointer(size, type, stride, SafePointerFromUInt(offset));
}

void GLESv1Decoder::s_glColorPointerOffset(void *self, GLint size, GLenum type, GLsizei stride, GLuint offset)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    ctx->bufferArray(GLDecoderContextData::COLOR_LOCATION, size, type, stride);
    ctx->glColorPointer(size, type, stride, SafePointerFromUInt(offset));
}

void GLESv1Decoder::s_glTexCoordPointerOffset(void *self, GLint size, GLenum type, GLsizei stride, GLuint offset)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    ctx->bufferArray(GLDecoderContextData::TEXCOORD0_LOCATION + (ctx->m_contextData ? ctx->m_contextData->clientUnit : 0), size, type, stride);
    ctx->glTexCoordPointer(size, type, stride, SafePointerFromUInt(offset));
}

void GLESv1Decoder::s_glNormalPointerOffset(void *self, GLenum type, GLsizei stride, GLuint offset)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    ctx->bufferArray(GLDecoderContextData::NORMAL_LOCATION, 3, type, stride);
    ctx->glNormalPointer(type, stride, SafePointerFromUInt(offset));
}

void GLESv1Decoder::s_glPointSizePointerOffset(void *self, GLenum type, GLsizei stride, GLuint offset)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    ctx->bufferArray(GLDecoderContextData::POINTSIZE_LOCATION, 1, type, stride);
    ctx->glPointSizePointerOES(type, stride, SafePointerFromUInt(offset));
}

void GLESv1Decoder::s_glWeightPointerOffset(void * self, GLint size, GLenum type, GLsizei stride, GLuint offset)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    ctx->bufferArray(GLDecoderContextData::WEIGHT_LOCATION, size, type, stride);
    ctx->glWeightPointerOES(size, type, stride, SafePointerFromUInt(offset));
}

void GLESv1Decoder::s_glMatrixIndexPointerOffset(void * self, GLint size, GLenum type, GLsizei stride, GLuint offset)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    ctx->bufferArray(GLDecoderContextData::MATRIXINDEX_LOCATION, size, type, stride);
    ctx->glMatrixIndexPointerOES(size, type, stride, SafePointerFromUInt(offset));
}



#define STORE_POINTER_DATA_OR_ABORT(location)    \
    if (ctx->m_contextData != NULL) {   \
        ctx->m_contextData->storePointerData((location), data, datalen); \
    } else { \
        return; \
    }

void GLESv1Decoder::s_glVertexPointerData(void *self, GLint size, GLenum type, GLsizei stride, void *data, GLuint datalen)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;

    STORE_POINTER_DATA_OR_ABORT(GLDecoderContextData::VERTEX_LOCATION);
    ctx->clientArray(GLDecoderContextData::VERTEX_LOCATION, size, type, datalen);

    ctx->glVertexPointer(size, type, 0, ctx->m_contextData->pointerData(GLDecoderContextData::VERTEX_LOCATION));
}

void GLESv1Decoder::s_glColorPointerData(void *self, GLint size, GLenum type, GLsizei stride, void *data, GLuint datalen)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;

    STORE_POINTER_DATA_OR_ABORT(GLDecoderContextData::COLOR_LOCATION);
    ctx->clientArray(GLDecoderContextData::COLOR_LOCATION, size, type, datalen);

    ctx->glColorPointer(size, type, 0, ctx->m_contextData->pointerData(GLDecoderContextData::COLOR_LOCATION));
}

void GLESv1Decoder::s_glTexCoordPointerData(void *self, GLint unit, GLint size, GLenum type, GLsizei stride, void *data, GLuint datalen)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    STORE_POINTER_DATA_OR_ABORT((GLDecoderContextData::PointerDataLocation)
                                (GLDecoderContextData::TEXCOORD0_LOCATION + unit));
    ctx->clientArray(GLDecoderContextData::TEXCOORD0_LOCATION + unit, size, type, datalen);

    ctx->glTexCoordPointer(size, type, 0,
                           ctx->m_contextData->pointerData((GLDecoderContextData::PointerDataLocation)
                                                           (GLDecoderContextData::TEXCOORD0_LOCATION + unit)));
}

void GLESv1Decoder::s_glNormalPointerData(void *self, GLenum type, GLsizei stride, void *data, GLuint datalen)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;

    STORE_POINTER_DATA_OR_ABORT(GLDecoderContextData::NORMAL_LOCATION);
    ctx->clientArray(GLDecoderContextData::NORMAL_LOCATION, 3, type, datalen);

    ctx->glNormalPointer(type, 0, ctx->m_contextData->pointerData(GLDecoderContextData::NORMAL_LOCATION));
}

void GLESv1Decoder::s_glPointSizePointerData(void *self, GLenum type, GLsizei stride, void *data, GLuint datalen)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;

    STORE_POINTER_DATA_OR_ABORT(GLDecoderContextData::POINTSIZE_LOCATION);
    ctx->clientArray(GLDecoderContextData::POINTSIZE_LOCATION, 1, type, datalen);

    ctx->glPointSizePointerOES(type, 0, ctx->m_contextData->pointerData(GLDecoderContextData::POINTSIZE_LOCATION));
}

void GLESv1Decoder::s_glWeightPointerData(void * self, GLint size, GLenum type, GLsizei stride, void * data, GLuint datalen)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;

    STORE_POINTER_DATA_OR_ABORT(GLDecoderContextData::WEIGHT_LOCATION);
    ctx->clientArray(GLDecoderContextData::WEIGHT_LOCATION, size, type, datalen);

    ctx->glWeightPointerOES(size, type, 0, ctx->m_contextData->pointerData(GLDecoderContextData::WEIGHT_LOCATION));
}

void GLESv1Decoder::s_glMatrixIndexPointerData(void * self, GLint size, GLenum type, GLsizei stride, void * data, GLuint datalen)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;

    STORE_POINTER_DATA_OR_ABORT(GLDecoderContextData::MATRIXINDEX_LOCATION);
    ctx->clientArray(GLDecoderContextData::MATRIXINDEX_LOCATION, size, type, datalen);

    ctx->glMatrixIndexPointerOES(size, type, 0, ctx->m_contextData->pointerData(GLDecoderContextData::MATRIXINDEX_LOCATION));
}

void GLESv1Decoder::s_glDrawElementsOffset(void *self, GLenum mode, GLsizei count, GLenum type, GLuint offset)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    // Without an index buffer the offset would be an address.
    GLint buffer = 0;
    ctx->glGetIntegerv(GL_ELEMENT_ARRAY_BUFFER_BINDING, &buffer);
    if (!buffer) return;
    ctx->guarded(0, [&] { ctx->glDrawElements(mode, count, type, SafePointerFromUInt(offset)); });
}

void GLESv1Decoder::s_glDrawElementsData(void *self, GLenum mode, GLsizei count, GLenum type, void * data, GLuint datalen)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)self;
    ctx->drawElements(mode, count, type, data, datalen);
}

void GLESv1Decoder::s_glGetCompressedTextureFormats(void *self, GLint count, GLint *data)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *) self;
    ctx->glGetIntegerv(GL_COMPRESSED_TEXTURE_FORMATS, data);
}

void *GLESv1Decoder::s_getProc(const char *name, void *userData)
{
    GLESv1Decoder *ctx = (GLESv1Decoder *)userData;

    if (ctx == NULL || ctx->m_glesDso == NULL) {
        return NULL;
    }

    void *func = NULL;
#ifdef USE_EGL_GETPROCADDRESS
    func = (void *) eglGetProcAddress(name);
#endif
    if (func == NULL) {
        func = (void *)(ctx->m_glesDso->findSymbol(name));
    }
    return func;
}
