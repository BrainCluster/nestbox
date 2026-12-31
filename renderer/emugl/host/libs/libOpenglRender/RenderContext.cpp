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
#include <mutex>
#include <set>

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

// Nestbox: the images that color buffers still have (RenderContext.h).
static std::mutex sImagesLock;
static std::set<uint64_t> sImages;

void nbImageMade(uint64_t id) {
    std::lock_guard<std::mutex> guard(sImagesLock);
    sImages.insert(id);
}

void nbImageGone(uint64_t id) {
    std::lock_guard<std::mutex> guard(sImagesLock);
    sImages.erase(id);
}

static bool nbImageAlive(uint64_t id) {
    std::lock_guard<std::mutex> guard(sImagesLock);
    return sImages.count(id) != 0;
}

RenderContext* RenderContext::create(EGLDisplay display,
                                     EGLConfig config,
                                     EGLContext sharedContext,
                                     bool isGl2,
                                     bool isGl3) {
    const EGLint version = !isGl2 ? 1 : isGl3 ? 3 : 2;
    const EGLint contextAttribs[] = {
        EGL_CONTEXT_CLIENT_VERSION, version,
        EGL_NONE
    };
    EGLContext context = s_egl.eglCreateContext(
            display, config, sharedContext, contextAttribs);
    if (context == EGL_NO_CONTEXT) {
        ERR("RenderContext::create: eglCreateContext (GLES %d, shared %p) failed 0x%x\n",
            version, sharedContext, s_egl.eglGetError());
        return NULL;
    }

    return new RenderContext(display, context, isGl2, isGl2 && isGl3);
}

RenderContext::RenderContext(EGLDisplay display,
                             EGLContext context,
                             bool isGl2,
                             bool isGl3) :
        mDisplay(display),
        mContext(context),
        mIsGl3(isGl3),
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
    // Textures of images that are gone (a closed or resized window) keep
    // their memory: they go when the next window comes. A context draws
    // into few windows.
    const size_t kMax = 8;
    for (size_t i = 0; i < mImageTextures.size();) {
        if (nbImageAlive(mImageTextures[i].first) && mImageTextures.size() < kMax) {
            i++;
            continue;
        }
        GLuint old = mImageTextures[i].second;
        if (mIsGl2) {
            s_gles2.glDeleteTextures(1, &old);
        } else {
            s_gles1.glDeleteTextures(1, &old);
        }
        mImageTextures.erase(mImageTextures.begin() + i);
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
