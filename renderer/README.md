# Nestbox GPU renderer

`libnbrender.so`: decodes the guest's OpenGL ES command stream and replays
it on the phone's own GPU. Built by Gradle (`app/build.gradle.kts`,
`externalNativeBuild`) from `CMakeLists.txt` here.

How it is used is in `docs/specs/display-input.md` section 9.

## Where the code comes from

| Directory | Origin | Licence |
|---|---|---|
| `emugl/` | Android emulator, `platform/external/qemu`, branch `emu-2.0-release`, directory `distrib/android-emugl` | Apache-2.0 (headers in the files) |
| `generated/` | output of `python tools/emugen.py --all` from the `.in`, `.attrib` and `.types` files under `emugl/host/libs/*_dec/` | generated |
| `nb/` | Nestbox | project licence |

This release was chosen because it is self-contained and speaks the base
protocol (render control, GLES 1.1, GLES 2.0) that an Android 7.1 guest's
`libEGL_emulation`, `libGLESv1_CM_emulation`, `libGLESv2_emulation` and
`gralloc.ranchu` use. Later releases add GLES 3 and optional features the
guest only uses when the host advertises them.

Not copied from upstream: the desktop-GL translator (`Translator/`), the
Windows, macOS and X11 window code, unit tests, bundled GL headers (the
NDK's are used).

`emugl/host/tools/emugen` is upstream's generator, kept for reference.
The build uses the Python port `tools/emugen.py` (decoder side only), so no
host compiler is needed. Regenerate after changing a protocol file.

## Changes to upstream files

Every change is marked with a `Nestbox:` comment.

| File | Change |
|---|---|
| `host/include/OpenglRender/render_api_platform_types.h` | `FBNativeWindowType` is `ANativeWindow*` on Android |
| `host/libs/libOpenGLESDispatch/{EGL,GLESv1,GLESv2}Dispatch.cpp` | load `libEGL.so`, `libGLESv1_CM.so`, `libGLESv2.so` instead of the translator |
| `shared/emugl/common/lazy_instance.cpp` | memory barriers for ARM |
| `host/libs/libOpenglRender/ColorBuffer.cpp`, `.h` | color buffers are `AHardwareBuffer`s (two per buffer) instead of plain textures, RGB565 for `GL_RGB` buffers; the blit buffer, into which `blitFromCurrentReadBuffer` copies the guest's window surface, takes that surface's format (RGBA8888, RGB565 or RGBX8888) and is made again when it changes: the GPU refuses (`GL_INVALID_OPERATION`) to copy a surface into an image with channels or a depth it does not have (card E5); each guest context keeps its texture of that image (`RenderContext::imageTexture`) instead of making one and binding the image every frame, which on Adreno mapped and cache-cleaned the whole buffer each time (two thirds of the renderer's time; a loading screen at 60 fps took a whole core per renderer thread, now a quarter); `glFlush` wherever a buffer passes from one context to another; local copy of one translator helper |
| `host/libs/GLESv2_dec/GLESv2Decoder.cpp` | `glShaderString`: whole-word `samplerExternalOES` the guest's encoder left (Android 11's Skia writes `precision mediump samplerExternalOES;`, which the encoder skips after deleting the shader's `#extension` line) becomes `sampler2D`, as the encoder does for declarations; without it the driver refused the shader and hardware bitmaps were not drawn (card E11) |
| `host/libs/libOpenglRender/FbConfig.cpp` | configs do not claim `EGL_OPENGL_ES3_BIT_KHR`: Android 11's compositor asks for an ES 3 context when they do, and the guest's EGL refuses it (card E11) |
| `host/libs/libOpenglRender/RenderControl.cpp` | `rcFBPost` counts frames (`nb_frame_posted`); `rcGetGLString`: version reported as ES 2.0 / ES-CM 1.1 and the extension list cut to a whitelist; `rcQueryEGLString`: fixed EGL 1.4 and two image extensions; display density 320 dpi; the calls emu-2.4 added (opcodes 10029 to 10035, `renderControl.in`) for Android 11's guest: `rcCreateColorBufferDMA` creates a buffer (`GL_RGB` there means RGBX_8888), the fence and DMA calls, which the guest uses only when the host offers them, are stubs (card E11); the later calls (opcodes 10036 to 10067, as in Android 13's guest): Android 13's composer creates the primary display with `rcCreateDisplayById` and `rcSetDisplayPoseDpi` at start whatever the host offers, so they answer success for display 0; the asynchronous forms do what their synchronous ones do; host composition, other displays, Vulkan, buffers and DMA reads are refused or ignored. `ColorBuffer.cpp`: half-float and 10-bit buffers (Android 12's surfaceflinger) are kept as RGBA8 |

Why the string changes matter (each cost a debugging session):

- With the host's `OpenGL ES 3.2` version string the guest's UI renderer
  (hwui) uses pixel buffer objects, which this protocol cannot carry, and
  then renders nothing: "Failed to map PBO", zero frames.
- With the host's EGL extensions the guest's compositor sees
  `EGL_ANDROID_native_fence_sync`, fails to create a fence for each
  buffer it releases, and never shows a window's second frame.
- A density of 72 dpi (upstream's placeholder) makes the guest lay out its
  UI at a quarter of its size.

## Glue (`nb/`)

- `nb_render.cpp`: JNI for `org.nestbox.app.Renderer`. Starts the render
  window, takes guest connections as descriptors (upstream listens on a
  socket), attaches and detaches the display `Surface`, and copies the
  renderer's `stdout`/`stderr` to logcat (tag `NestboxGL`).
- `NativeSubWindow_android.cpp`: the "sub-window" is the app's `Surface`.

## Debugging

- `./gradlew -PnbGlErrors :app:assembleDebug` builds with a `glGetError`
  after every decoded command; errors are logged with the guest call's
  name.
- `SHOW_FPS_STATS=1` in the environment makes the renderer log posted
  frames per second.
- `sh tools/gpu_cycle.sh [seconds] [open]` rebuilds, restarts the guest in
  GPU mode and prints the renderer's log.

## Known problems

- One lock serialises all decoding (as upstream): one guest thread renders
  at a time. Not a bottleneck at 60 fps in the UI (card G14).
- (Fixed 2026-11-30, card E5: guest windows whose surface format differed
  from their color buffer's stayed black, GLES 1 or 2: a 16-bit window
  (Angry Birds) or a 24-bit one without alpha in an RGBA buffer (Cut the
  Rope). Each frame's copy, `glCopyTexSubImage2D` in
  `ColorBuffer::blitFromCurrentReadBuffer`, failed with
  `GL_INVALID_OPERATION`; `-PnbGlErrors` reported it at the next decoded
  call.)
- The guest's Gallery logs `GL error: 1282` while drawing.
- No vsync from the host.
