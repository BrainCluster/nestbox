# Host GPU renderer for the guest's OpenGL ES (card G7).
#
# The guest's emulator GL libraries send their GL calls as a byte stream;
# this library decodes the stream and replays it on the phone's own
# OpenGL ES. It is the "emugl" host renderer of the Android emulator
# (emu-2.0-release, Apache-2.0, under emugl/) without its desktop-GL
# translator, plus the glue under nb/.
#
# generated/ is produced by `python tools/emugen.py --all` and checked in.

cmake_minimum_required(VERSION 3.22)
project(nbrender CXX C)

set(CMAKE_CXX_STANDARD 14)
set(E ${CMAKE_CURRENT_SOURCE_DIR}/emugl)
set(G ${CMAKE_CURRENT_SOURCE_DIR}/generated)

add_library(nbrender SHARED
    # shared/emugl/common
    ${E}/shared/emugl/common/crash_reporter.cpp
    ${E}/shared/emugl/common/id_to_object_map.cpp
    ${E}/shared/emugl/common/lazy_instance.cpp
    ${E}/shared/emugl/common/logging.cpp
    ${E}/shared/emugl/common/message_channel.cpp
    ${E}/shared/emugl/common/pod_vector.cpp
    ${E}/shared/emugl/common/shared_library.cpp
    ${E}/shared/emugl/common/smart_ptr.cpp
    ${E}/shared/emugl/common/sockets.cpp
    ${E}/shared/emugl/common/thread_pthread.cpp
    ${E}/shared/emugl/common/thread_store.cpp
    # shared/OpenglCodecCommon
    ${E}/shared/OpenglCodecCommon/ChecksumCalculator.cpp
    ${E}/shared/OpenglCodecCommon/ChecksumCalculatorThreadInfo.cpp
    ${E}/shared/OpenglCodecCommon/glUtils.cpp
    # decoders
    ${E}/host/libs/GLESv1_dec/GLESv1Decoder.cpp
    ${E}/host/libs/GLESv2_dec/GLESv2Decoder.cpp
    ${G}/gles1_dec.cpp
    ${G}/gles1_server_context.cpp
    ${G}/gles2_dec.cpp
    ${G}/gles2_server_context.cpp
    ${G}/renderControl_dec.cpp
    ${G}/renderControl_server_context.cpp
    # dispatch to the host's GL libraries
    ${E}/host/libs/libOpenGLESDispatch/EGLDispatch.cpp
    ${E}/host/libs/libOpenGLESDispatch/GLESv1Dispatch.cpp
    ${E}/host/libs/libOpenGLESDispatch/GLESv2Dispatch.cpp
    # the renderer
    ${E}/host/libs/libOpenglRender/ColorBuffer.cpp
    ${E}/host/libs/libOpenglRender/FbConfig.cpp
    ${E}/host/libs/libOpenglRender/FrameBuffer.cpp
    ${E}/host/libs/libOpenglRender/ReadBuffer.cpp
    ${E}/host/libs/libOpenglRender/RenderContext.cpp
    ${E}/host/libs/libOpenglRender/RenderControl.cpp
    ${E}/host/libs/libOpenglRender/RenderThread.cpp
    ${E}/host/libs/libOpenglRender/RenderThreadInfo.cpp
    ${E}/host/libs/libOpenglRender/RenderWindow.cpp
    ${E}/host/libs/libOpenglRender/SocketStream.cpp
    ${E}/host/libs/libOpenglRender/TextureDraw.cpp
    ${E}/host/libs/libOpenglRender/FrameFence.cpp
    ${E}/host/libs/libOpenglRender/TextureResize.cpp
    ${E}/host/libs/libOpenglRender/TimeUtils.cpp
    ${E}/host/libs/libOpenglRender/UnixStream.cpp
    ${E}/host/libs/libOpenglRender/WindowSurface.cpp
    # Nestbox glue
    nb/NativeSubWindow_android.cpp
    nb/nb_render.cpp
)

target_include_directories(nbrender PRIVATE
    ${E}/host/include
    ${E}/host/include/libOpenglRender
    ${E}/host/libs/libOpenglRender
    ${E}/host/libs/GLESv1_dec
    ${E}/host/libs/GLESv2_dec
    ${E}/host/libs/renderControl_dec
    ${E}/shared
    ${E}/shared/OpenglCodecCommon
    ${G}
)

target_compile_definitions(nbrender PRIVATE
    EMUGL_BUILD=1
    # Entry points of the decoders keep the C calling convention.
    gles1_APIENTRY=
    gles2_APIENTRY=
    renderControl_APIENTRY=
)
# Debugging aid: report the host's GL error after every decoded batch,
# with the name of the last guest call. Costs a glGetError per batch.
option(NB_GL_ERRORS "Log host GL errors caused by guest calls" OFF)
if(NB_GL_ERRORS)
    target_compile_definitions(nbrender PRIVATE CHECK_GL_ERROR=1 CHECK_GLERROR=1)
endif()
# Upstream code predates current compilers; its warnings are not ours.
target_compile_options(nbrender PRIVATE -w -fvisibility=hidden -fno-strict-aliasing)
# Loadable on devices with 16 KB pages.
target_link_options(nbrender PRIVATE -Wl,-z,max-page-size=16384)
# Reproducible builds (docs/specs/release.md): no machine paths in the
# library (file names in assertions and debug information).
target_compile_options(nbrender PRIVATE
    "-ffile-prefix-map=${CMAKE_SOURCE_DIR}=/renderer"
    "-ffile-prefix-map=${CMAKE_BINARY_DIR}=/build"
    "-ffile-prefix-map=${ANDROID_NDK}=/ndk")
target_link_libraries(nbrender PRIVATE android nativewindow log EGL GLESv2 GLESv1_CM dl)
