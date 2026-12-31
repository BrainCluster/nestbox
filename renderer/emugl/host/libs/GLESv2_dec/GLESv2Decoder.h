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

#ifndef _GL2_DECODER_H_
#define _GL2_DECODER_H_

#include "gles2_dec.h"
#include "GLDecoderContextData.h"
#include "emugl/common/shared_library.h"

class GLESv2Decoder : public gles2_decoder_context_t
{
public:
    typedef void *(*get_proc_func_t)(const char *name, void *userData);
    GLESv2Decoder();
    ~GLESv2Decoder();
    int initGL(get_proc_func_t getProcFunc, void *getProcFuncData);
    void setContextData(GLDecoderContextData *contextData) { m_contextData = contextData; }
    // Nestbox: the driver's sync object of a guest's handle; NULL without one.
    static GLsync syncOf(uint64_t handle);
private:
    GLDecoderContextData *m_contextData;
    emugl::SharedLibrary* m_GL2library;

    static void *s_getProc(const char *name, void *userData);
    static void gles2_APIENTRY s_glGetCompressedTextureFormats(void *self, int count, GLint *formats);
    static void gles2_APIENTRY s_glVertexAttribPointerData(void *self, GLuint indx, GLint size, GLenum type,
                                      GLboolean normalized, GLsizei stride,  void * data, GLuint datalen);
    static void gles2_APIENTRY s_glVertexAttribPointerOffset(void *self, GLuint indx, GLint size, GLenum type,
                                        GLboolean normalized, GLsizei stride,  GLuint offset);

    static void gles2_APIENTRY s_glDrawElementsOffset(void *self, GLenum mode, GLsizei count, GLenum type, GLuint offset);
    static void gles2_APIENTRY s_glDrawElementsData(void *self, GLenum mode, GLsizei count, GLenum type, void * data, GLuint datalen);
    static void gles2_APIENTRY s_glShaderString(void *self, GLuint shader, const GLchar* string, GLsizei len);
    static int  gles2_APIENTRY s_glFinishRoundTrip(void *self);

    // Nestbox: draws leave out enabled arrays without data (see
    // GLDecoderContextData). These replace calls that carry no |self|.
    static void gles2_APIENTRY guardDrawArrays(GLenum mode, GLint first, GLsizei count);
    static void gles2_APIENTRY guardDeleteBuffers(GLsizei n, const GLuint* names);
    static void gles2_APIENTRY guardEnableArray(GLuint index);
    static void gles2_APIENTRY guardDisableArray(GLuint index);
    glEnableVertexAttribArray_server_proc_t m_enableArray;
    glDisableVertexAttribArray_server_proc_t m_disableArray;
    template <class Draw> void guarded(uint64_t vertices, uint64_t instances, Draw draw);
    template <class Draw> void guardedIndices(GLsizei count, GLenum type, const void* data, GLuint datalen,
                                              uint64_t instances, Draw draw);
    template <class Draw> void guardedOffset(uint64_t instances, Draw draw);
    void drawElements(GLenum mode, GLsizei count, GLenum type, const void* data, GLuint datalen);
    void bufferArray(unsigned loc, GLint size, GLenum type, GLsizei stride);
    glDrawArrays_server_proc_t m_drawArrays;
    glDeleteBuffers_server_proc_t m_deleteBuffers;

    // Nestbox: vertex array objects, whose arrays the guards follow.
    static void gles2_APIENTRY genVertexArrays(GLsizei n, GLuint* arrays);
    static void gles2_APIENTRY guardBindVertexArray(GLuint array);
    static void gles2_APIENTRY guardDeleteVertexArrays(GLsizei n, const GLuint* arrays);
    static GLboolean gles2_APIENTRY isVertexArray(GLuint array);
    glGenVertexArraysOES_server_proc_t m_genVertexArrays;
    glBindVertexArrayOES_server_proc_t m_bindVertexArray;
    glDeleteVertexArraysOES_server_proc_t m_deleteVertexArrays;
    glIsVertexArrayOES_server_proc_t m_isVertexArray;

    // Nestbox: OpenGL ES 3.
    void initES3();
    static bool hasBuffer(GLenum binding);
    static void gles2_APIENTRY guardDivisor(GLuint index, GLuint divisor);
    static void gles2_APIENTRY guardAttribBinding(GLuint index, GLuint binding);
    static void gles2_APIENTRY guardBindVertexBuffer(GLuint binding, GLuint buffer, GLintptr offset, GLintptr stride);
    static void gles2_APIENTRY guardDrawArraysInstanced(GLenum mode, GLint first, GLsizei count, GLsizei instances);
    glVertexAttribDivisor_server_proc_t m_divisor;
    glVertexAttribBinding_server_proc_t m_attribBinding;
    glBindVertexBuffer_server_proc_t m_bindVertexBuffer;
    glDrawArraysInstanced_server_proc_t m_drawArraysInstanced;

    // Nestbox: GL_MAX_VERTEX_ATTRIBS as the guest's library can keep them.
    static void gles2_APIENTRY cappedGetIntegerv(GLenum pname, GLint* params);
    static void gles2_APIENTRY cappedGetFloatv(GLenum pname, GLfloat* params);
    glGetIntegerv_server_proc_t m_getIntegerv;
    template <class Point>
    void clientArray(GLuint loc, GLint size, GLenum type, void* data, GLuint datalen, Point point);
    static void gles2_APIENTRY getProgramiv(GLuint program, GLenum pname, GLint* params);
    static void gles2_APIENTRY refuseProgramBinary(GLuint program, GLenum, const void* binary, GLsizei length);
    static void gles2_APIENTRY noProgramBinary(GLuint, GLsizei, GLsizei* length, GLenum* format, void*);
    glGetProgramiv_server_proc_t m_getProgramiv;
    glProgramBinary_server_proc_t m_programBinary;
    glGetFloatv_server_proc_t m_getFloatv;
};
#endif
