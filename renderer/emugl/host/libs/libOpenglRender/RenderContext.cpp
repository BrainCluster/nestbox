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
#include "RenderContext.h"
#include "FrameFence.h"

#include "ErrorLog.h"

#include "OpenGLESDispatch/EGLDispatch.h"
#include "DispatchTables.h"

#include <atomic>

// Nestbox: names for textures of our own in a guest's context. Guest texture
// names reach the driver as they are, and a program may bind or delete any
// name, made by glGenTextures or not. With a name from glGenTextures, a game
// that deleted one it did not own took the texture its frames are copied
// through, and its window stayed black. No program counts this far; the
// names are unique because contexts can share their textures.
static GLuint nextOwnTexture() {
    static std::atomic<GLuint> next(0x6e620000);
    return next++;
}

RenderContext* RenderContext::create(EGLDisplay display,
                                     EGLConfig config,
                                     EGLContext sharedContext,
                                     bool isGl2) {
    const EGLint contextAttribs[] = {
        EGL_CONTEXT_CLIENT_VERSION, isGl2 ? 2 : 1,
        EGL_NONE
    };
    EGLContext context = s_egl.eglCreateContext(
            display, config, sharedContext, contextAttribs);
    if (context == EGL_NO_CONTEXT) {
        ERR("RenderContext::create: eglCreateContext (GLES %d, shared %p) failed 0x%x\n",
            isGl2 ? 2 : 1, sharedContext, s_egl.eglGetError());
        return NULL;
    }

    return new RenderContext(display, context, isGl2);
}

RenderContext::RenderContext(EGLDisplay display,
                             EGLContext context,
                             bool isGl2) :
        mDisplay(display),
        mContext(context),
        mIsGl2(isGl2),
        mContextData() {}

RenderContext::~RenderContext() {
    if (mContext != EGL_NO_CONTEXT) {
        nbFenceForget(mContext);
        s_egl.eglDestroyContext(mDisplay, mContext);
    }
}

// Nestbox: see RenderContext.h.
GLuint RenderContext::imageTexture(uint64_t id, EGLImageKHR image) {
    for (size_t i = 0; i < mImageTextures.size(); i++) {
        if (mImageTextures[i].first == id) {
            return mImageTextures[i].second;
        }
    }
    // A context draws into few windows; textures of images that are gone
    // (a resized window) go when the cache is full.
    const size_t kMax = 8;
    if (mImageTextures.size() >= kMax) {
        GLuint old = mImageTextures[0].second;
        if (mIsGl2) {
            s_gles2.glDeleteTextures(1, &old);
        } else {
            s_gles1.glDeleteTextures(1, &old);
        }
        mImageTextures.erase(mImageTextures.begin());
    }
    const GLuint tex = nextOwnTexture();
    if (mIsGl2) {
        s_gles2.glBindTexture(GL_TEXTURE_2D, tex);
        s_gles2.glEGLImageTargetTexture2DOES(GL_TEXTURE_2D, image);
    } else {
        s_gles1.glBindTexture(GL_TEXTURE_2D, tex);
        s_gles1.glEGLImageTargetTexture2DOES(GL_TEXTURE_2D, image);
    }
    mImageTextures.push_back(std::make_pair(id, tex));
    return tex;
}
