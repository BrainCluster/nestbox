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
#ifndef _LIBRENDER_RENDER_CONTEXT_H
#define _LIBRENDER_RENDER_CONTEXT_H

#include "emugl/common/smart_ptr.h"
#include "GLDecoderContextData.h"

#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES/gl.h>

#include <stdint.h>
#include <vector>

// A class used to model a guest EGLContext. This simply wraps a host
// EGLContext, associated with an GLDecoderContextData instance that is
// used to store copies of guest-side arrays.
class RenderContext {
public:
    // Create a new RenderContext instance.
    // |display| is the host EGLDisplay handle.
    // |config| is the host EGLConfig to use.
    // |sharedContext| is either EGL_NO_CONTEXT of a host EGLContext handle.
    // |isGl2| is true iff the new context will be used with GLESv2, or
    // GLESv1 otherwise.
    // Nestbox: |isGl3| asks for a GLES 3 context (with |isGl2|).
    static RenderContext *create(EGLDisplay display,
                                 EGLConfig config,
                                 EGLContext sharedContext,
                                 bool isGL2 = false,
                                 bool isGl3 = false);

    // Destructor.
    ~RenderContext();

    // Retrieve host EGLContext value.
    EGLContext getEGLContext() const { return mContext; }

    // Return true iff this is a GLESv2 context.
    bool isGL2() const { return mIsGl2; }

    // Nestbox: true iff this is a GLES 3 context, which is a GLESv2 one too.
    bool isGL3() const { return mIsGl3; }

    // Retrieve GLDecoderContextData instance reference for this
    // RenderContext instance.
    GLDecoderContextData& decoderContextData() { return mContextData; }

    // Nestbox: a texture of this context bound to |image| (identified by
    // |id|, unique for the renderer's life), made once and kept: binding an
    // EGLImage to a texture costs a mapping and a cache clean of the whole
    // buffer on Adreno, which ColorBuffer::blitFromCurrentReadBuffer did
    // every frame. Must be called with this context current. The texture
    // binding of GL_TEXTURE_2D is left changed.
    GLuint imageTexture(uint64_t id, EGLImageKHR image);

private:
    RenderContext();

    RenderContext(EGLDisplay display,
                  EGLContext context,
                  bool isGl2,
                  bool isGl3);

private:
    EGLDisplay mDisplay;
    EGLContext mContext;
    bool mIsGl3;
    bool mIsGl2;
    GLDecoderContextData mContextData;
    // Nestbox: imageTexture's cache, oldest first.
    std::vector<std::pair<uint64_t, GLuint> > mImageTextures;
};

typedef emugl::SmartPtr<RenderContext> RenderContextPtr;

// Nestbox: which ids of imageTexture still have their image.
void nbImageMade(uint64_t id);
void nbImageGone(uint64_t id);

#endif  // _LIBRENDER_RENDER_CONTEXT_H
