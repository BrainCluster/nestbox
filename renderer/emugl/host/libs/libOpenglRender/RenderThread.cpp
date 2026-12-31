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
#include "RenderThread.h"

#include "FrameBuffer.h"
#include "FrameFence.h"
#include "DispatchTables.h"
#include "ReadBuffer.h"
#include "RenderControl.h"
#include "RenderThreadInfo.h"
#include "TimeUtils.h"

#include "OpenGLESDispatch/EGLDispatch.h"
#include "OpenGLESDispatch/GLESv2Dispatch.h"
#include "OpenGLESDispatch/GLESv1Dispatch.h"
#include "../../../shared/OpenglCodecCommon/ChecksumCalculatorThreadInfo.h"

#define STREAM_BUFFER_SIZE 4*1024*1024

RenderThread::RenderThread(IOStream *stream, emugl::Mutex *lock) :
        emugl::Thread(),
        m_lock(lock),
        m_stream(stream) {}

RenderThread::~RenderThread() {
    delete m_stream;
}

// static
RenderThread* RenderThread::create(IOStream *stream, emugl::Mutex *lock) {
    return new RenderThread(stream, lock);
}

void RenderThread::forceStop() {
    m_stream->forceStop();
}

// Nestbox: the guest names an image by its handle (FrameBuffer::clientImage).
// One that is not its own is ignored: the driver would take it for a pointer.
template <typename Dispatch, Dispatch* gl>
static void imageTargetTexture(GLenum target, GLeglImageOES handle) {
    EGLImageKHR image = FrameBuffer::getFB()->clientImage(
            static_cast<HandleType>(reinterpret_cast<uintptr_t>(handle)));
    if (image != EGL_NO_IMAGE_KHR) gl->glEGLImageTargetTexture2DOES(target, image);
}

template <typename Dispatch, Dispatch* gl>
static void imageTargetRenderbuffer(GLenum target, GLeglImageOES handle) {
    EGLImageKHR image = FrameBuffer::getFB()->clientImage(
            static_cast<HandleType>(reinterpret_cast<uintptr_t>(handle)));
    if (image != EGL_NO_IMAGE_KHR) gl->glEGLImageTargetRenderbufferStorageOES(target, image);
}

// Nestbox: the end of a guest's frame, and its glFinish: a fence instead of
// waiting for the GPU with the lock held (FrameFence.cpp).
template <typename Dispatch, Dispatch* gl>
static int finishRoundTrip(void*) {
    if (!nbFencePublish()) gl->glFinish();
    return 0;
}

// Nestbox: glGetUniformBlockIndex, a call of OpenGL ES 3 (opcode 2281 in the
// encoders of Android 9 and later). Some games ask it on any version; on a
// phone the library answers that there is no such block. The guest waits for
// the answer, so without one the game stood still. Returns the bytes used.
static size_t answerUniformBlockIndex(unsigned char* buf, size_t len, IOStream* stream)
{
    uint32_t cmd[2];
    if (len < sizeof(cmd)) return 0;
    memcpy(cmd, buf, sizeof(cmd));
    const size_t checksumSize = ChecksumCalculatorThreadInfo::checksumByteSize();
    if (cmd[0] != 2281 || cmd[1] > len || cmd[1] < sizeof(cmd) + checksumSize) return 0;
    const bool useChecksum = ChecksumCalculatorThreadInfo::getVersion() > 0;
    if (useChecksum) {
        ChecksumCalculatorThreadInfo::validOrDie(buf, cmd[1] - checksumSize,
                buf + cmd[1] - checksumSize, checksumSize,
                "glGetUniformBlockIndex: GL checksumCalculator failure\n");
    }
    const uint32_t none = 0xFFFFFFFFu;  // GL_INVALID_INDEX
    unsigned char* out = (unsigned char*)stream->alloc(sizeof(none) + checksumSize);
    memcpy(out, &none, sizeof(none));
    if (useChecksum) {
        ChecksumCalculatorThreadInfo::writeChecksum(out, sizeof(none), out + sizeof(none),
                                                    checksumSize);
    }
    stream->flush();
    return cmd[1];
}

// Nestbox (nb/nb_render.cpp): a guest connection has ended.
extern "C" void nb_client_gone(void);

intptr_t RenderThread::main() {
    RenderThreadInfo tInfo;
    ChecksumCalculatorThreadInfo tChecksumInfo;
    tInfo.m_pid = m_pid;

    //
    // initialize decoders
    //
    tInfo.m_glDec.initGL(gles1_dispatch_get_proc_func, NULL);
    tInfo.m_gl2Dec.initGL(gles2_dispatch_get_proc_func, NULL);
    tInfo.m_glDec.glEGLImageTargetTexture2DOES = imageTargetTexture<GLESv1Dispatch, &s_gles1>;
    tInfo.m_glDec.glEGLImageTargetRenderbufferStorageOES =
            imageTargetRenderbuffer<GLESv1Dispatch, &s_gles1>;
    tInfo.m_gl2Dec.glEGLImageTargetTexture2DOES = imageTargetTexture<GLESv2Dispatch, &s_gles2>;
    tInfo.m_gl2Dec.glEGLImageTargetRenderbufferStorageOES =
            imageTargetRenderbuffer<GLESv2Dispatch, &s_gles2>;
    tInfo.m_glDec.glFinishRoundTrip = finishRoundTrip<GLESv1Dispatch, &s_gles1>;
    tInfo.m_gl2Dec.glFinishRoundTrip = finishRoundTrip<GLESv2Dispatch, &s_gles2>;
    initRenderControlContext(&tInfo.m_rcDec);

    ReadBuffer readBuf(STREAM_BUFFER_SIZE);

    int stats_totalBytes = 0;
    long long stats_t0 = GetCurrentTimeMS();

    //
    // open dump file if RENDER_DUMP_DIR is defined
    //
    const char *dump_dir = getenv("RENDERER_DUMP_DIR");
    FILE *dumpFP = NULL;
    if (dump_dir) {
        size_t bsize = strlen(dump_dir) + 32;
        char *fname = new char[bsize];
        snprintf(fname,bsize,"%s/stream_%p", dump_dir, this);
        dumpFP = fopen(fname, "wb");
        if (!dumpFP) {
            fprintf(stderr,"Warning: stream dump failed to open file %s\n",fname);
        }
        delete [] fname;
    }

    bool toldUnknown = false;  // Nestbox
    while (1) {

        int stat = readBuf.getData(m_stream);
        if (stat <= 0) {
            break;
        }

        //
        // log received bandwidth statistics
        //
        stats_totalBytes += readBuf.validData();
        long long dt = GetCurrentTimeMS() - stats_t0;
        if (dt > 1000) {
            //float dts = (float)dt / 1000.0f;
            //printf("Used Bandwidth %5.3f MB/s\n", ((float)stats_totalBytes / dts) / (1024.0f*1024.0f));
            stats_totalBytes = 0;
            stats_t0 = GetCurrentTimeMS();
        }

        //
        // dump stream to file if needed
        //
        if (dumpFP) {
            int skip = readBuf.validData() - stat;
            fwrite(readBuf.buf()+skip, 1, readBuf.validData()-skip, dumpFP);
            fflush(dumpFP);
        }

        // Nestbox: a big command (a video frame, a texture) arrives in many
        // pieces. The decoders can do nothing before the last one, so do not
        // wait for the lock of all render threads at each. The three
        // protocols have the same header: opcode, length of the command.
        if (readBuf.validData() >= 8 &&
            *(const uint32_t*)(readBuf.buf() + 4) > readBuf.validData()) {
            continue;
        }

        bool progress;
        do {
            progress = false;

            m_lock->lock();
            // Nestbox: a buffer this program was told about may still be
            // drawn by another. What it draws now comes after that.
            nbFenceWait();
            //
            // try to process some of the command buffer using the GLESv1 decoder
            //
            size_t last = tInfo.m_glDec.decode(readBuf.buf(), readBuf.validData(), m_stream);
            if (last > 0) {
                progress = true;
                readBuf.consume(last);
            }

            //
            // try to process some of the command buffer using the GLESv2 decoder
            //
            last = tInfo.m_gl2Dec.decode(readBuf.buf(), readBuf.validData(), m_stream);
            if (last > 0) {
                progress = true;
                readBuf.consume(last);
            }

            //
            // try to process some of the command buffer using the
            // renderControl decoder
            //
            last = tInfo.m_rcDec.decode(readBuf.buf(), readBuf.validData(), m_stream);
            if (last > 0) {
                readBuf.consume(last);
                progress = true;
            }

            last = answerUniformBlockIndex(readBuf.buf(), readBuf.validData(), m_stream);
            if (last > 0) {
                readBuf.consume(last);
                progress = true;
            }

            m_lock->unlock();

        } while( progress && readBuf.validData() > 0 );

        // Nestbox: a whole command that none of the decoders knows. The
        // guest may wait for its answer for ever; say which one it is.
        if (readBuf.validData() >= 8 && !toldUnknown &&
            *(const uint32_t*)(readBuf.buf() + 4) <= readBuf.validData()) {
            const uint32_t* cmd = (const uint32_t*)readBuf.buf();
            fprintf(stderr, "ERROR: unknown command %u, %u bytes, from guest process %d\n",
                    cmd[0], cmd[1], m_pid);
            toldUnknown = true;
        }

    }

    if (dumpFP) {
        fclose(dumpFP);
    }

    //
    // Release references to the current thread's context/surfaces if any
    //
    FrameBuffer::getFB()->bindContext(0, 0, 0);
    if (tInfo.currContext || tInfo.currDrawSurf || tInfo.currReadSurf) {
        fprintf(stderr, "ERROR: RenderThread exiting with current context/surfaces\n");
    }

    FrameBuffer::getFB()->drainWindowSurface();

    FrameBuffer::getFB()->drainRenderContext();

    nb_client_gone();  // Nestbox

    return 0;
}
