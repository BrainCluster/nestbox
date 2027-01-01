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
guest only uses when the host advertises them. The GLES 3 commands (opcodes
2256 to 2474) come from such a release: `gles2.in`, `gles2.attrib` and
`gles2.types` have them from branch `emu-31-release`, without the marks its
snapshots need; their numbers and arguments are those of Android 9 to 13's
encoders. What they do in `GLESv2Decoder.cpp` is Nestbox's own.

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
| `host/libs/libOpenglRender/ColorBuffer.cpp`, `.h` | color buffers are `AHardwareBuffer`s (two per buffer) instead of plain textures, RGB565 for `GL_RGB` buffers; the blit buffer, into which `blitFromCurrentReadBuffer` copies the guest's window surface, takes that surface's format (RGBA8888, RGB565 or RGBX8888) and is made again when it changes: the GPU refuses (`GL_INVALID_OPERATION`) to copy a surface into an image with channels or a depth it does not have (card E5); each guest context keeps its texture of that image (`RenderContext::imageTexture`) instead of making one and binding the image every frame, which on Adreno mapped and cache-cleaned the whole buffer each time (two thirds of the renderer's time; a loading screen at 60 fps took a whole core per renderer thread, now a quarter), under a name from 0x6e620000 up: guest texture names reach the driver as they are, and a GL ES 1 game that deleted a name it had not made took this texture when it had an ordinary one, and its window stayed black; the copy is taken from the window even when the program swaps with a framebuffer object of its own bound, which also gave a black window (both: `testapps/misbehave`, modes `gl1names`, `gl2names`, `gl1fbo`, `gl2fbo`); `glFlush` wherever a buffer passes from one context to another; local copy of one translator helper |
| `host/libs/GLESv2_dec/GLESv2Decoder.cpp` | `glShaderString`: whole-word `samplerExternalOES` the guest's encoder left (Android 11's Skia writes `precision mediump samplerExternalOES;`, which the encoder skips after deleting the shader's `#extension` line) becomes `sampler2D`, as the encoder does for declarations; without it the driver refused the shader and hardware bitmaps were not drawn (card E11) |
| `host/libs/GLESv1_dec/GLESv1Decoder.*`, `host/libs/GLESv2_dec/GLESv2Decoder.*`, `shared/OpenglCodecCommon/GLDecoderContextData.h` | draws leave out enabled vertex arrays that have no data, or client data for fewer vertices than the draw needs (GL ES 1 without vertices: no draw), and indexed draws need an index buffer or enough indices. The driver runs here and read such arrays at address 0, which ended the renderer and with it the whole virtual phone. Guests send them when a program enables an array it never described, describes it in a way the driver refuses, or is made for Android 1.x and passes a buffer that is not direct (Android 4.4 then sends no pointer at all). Tests: `testapps/misbehave`, modes `gl1arrays`, `gl2arrays` |
| `host/libs/GLESv2_dec/GLESv2Decoder.*` | `GL_MAX_VERTEX_ATTRIBS` is at most 16, the length of the guest library's own list (`CODEC_MAX_VERTEX_ATTRIBUTES`), as in the emulator. Up to Android 11 that library passes the renderer's answer on and checks indices against it: told an Adreno's 32, Android 11's Skia switched off arrays 16 to 31, which wrote past the end of the list and damaged the heap (Settings, SystemUI and the launcher crashed at random). Test: `testapps/misbehave`, mode `gl2limits` |
| `host/libs/GLESv2_dec/gles2.*`, `GLESv2Decoder.*`, `shared/OpenglCodecCommon/GLDecoderContextData.h` | GLES 3: mapped buffers, sync objects as numbers (a 32-bit guest keeps 32 bits of them), draws with instances, whose arrays without data are left out like the other draws', and no program binaries (display-input.md section 9.8) |
| `host/libs/libOpenglRender/RenderContext.*`, `FrameBuffer.*`, `ColorBuffer.cpp` | GLES 3 contexts; a frame's copy leaves a program's own read framebuffer and `glReadBuffer` as they were |
| `host/libs/libOpenglRender/FrameBuffer.cpp`, `.h`, `RenderThread.cpp`, `.h`, `RenderThreadInfo.h` | color buffer references are counted per guest process (each render thread knows its connection's pid); `releaseProcess` drops what a dead process still holds (see Glue) |
| `host/libs/libOpenglRender/RenderThread.cpp` | a command that has not arrived whole does not go to the decoders: each piece of a video frame or texture waited for the lock of all render threads for nothing |
| `host/libs/libOpenglRender/FrameFence.cpp`, `.h` (new), used in `RenderThread.cpp`, `ColorBuffer.cpp`, `FrameBuffer.cpp`, `RenderContext.cpp` | the guest's `glFinish` leaves a fence that the other contexts make the GPU wait for, instead of waiting for the GPU with the lock held (display-input.md section 9.7) |
| `host/libs/libOpenglRender/FbConfig.cpp` | configs claim `EGL_OPENGL_ES3_BIT_KHR` only when the guest is offered GLES 3 (display-input.md section 9.8): Android 11's compositor asks for an ES 3 context when they do, and the guest's EGL refuses it otherwise (card E11) |
| `host/libs/libOpenglRender/RenderControl.cpp` | `rcFBPost` counts frames (`nb_frame_posted`); `rcGetGLString`: version reported as ES 2.0 / ES-CM 1.1, or ES 3.0 for a GLES 3 context, and the extension list cut to a whitelist, `ANDROID_EMU_gles_max_version_3_0` for Android 9 and later (display-input.md section 9.8), `ANDROID_EMU_gles_no_host_error` for Android 9 only (display-input.md section 9.5); `rcQueryEGLString`: fixed EGL 1.4 and two image extensions; display density 320 dpi; the calls emu-2.4 added (opcodes 10029 to 10035, `renderControl.in`) for Android 11's guest: `rcCreateColorBufferDMA` creates a buffer (`GL_RGB` there means RGBX_8888), the fence and DMA calls, which the guest uses only when the host offers them, are stubs (card E11); the later calls (opcodes 10036 to 10067, as in Android 13's guest): Android 13's composer creates the primary display with `rcCreateDisplayById` and `rcSetDisplayPoseDpi` at start whatever the host offers, so they answer success for display 0; the asynchronous forms do what their synchronous ones do; host composition, other displays, Vulkan, buffers and DMA reads are refused or ignored. `ColorBuffer.cpp`: half-float and 10-bit buffers (Android 12's surfaceflinger) are kept as RGBA8 |
| `host/libs/libOpenglRender/ColorBuffer.*`, `TextureDraw.*`, `FrameBuffer.*`, `RenderControl.cpp` | YUV buffers (Android 11 to 13's video): a color buffer created with the framework format YV12 or YUV_420_888 is RGBA here, and its content comes as one block of planes, which `drawYuv` converts (BT.709 from 1280 pixels up, else BT.601, as Android assumes). The guest's patched encoder (`nb-run.rs`, `PATCHES`) sends every whole buffer as an `rcUpdateColorBuffer` of `GL_LUMINANCE` bytes, height 1, with the real format and type in `x` and `y`. `ANDROID_EMU_YUV_Cache` is advertised, so that the guest leaves the conversion to the host |

Why the string changes matter (each cost a debugging session):

- With the host's `OpenGL ES 3.2` version string the guest's UI renderer
  (hwui) uses pixel buffer objects, which Android 4.4 to 7.1's library
  cannot carry, and then renders nothing: "Failed to map PBO", zero frames.
  Only guests that are offered GLES 3 hear of it (display-input.md 9.8).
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
  Each connection's guest process is its socket's peer (`SO_PEERCRED`:
  the shim connects from inside the guest process). When a connection
  arrives, processes with color buffer references, none of the
  connections left and no longer alive (gone from `/proc`, a zombie, or
  another process under the pid: the start time differs) lose those
  references, logged as "guest process N is gone".
- `NativeSubWindow_android.cpp`: the "sub-window" is the app's `Surface`.

## On the CPU: SwiftShader (card G15)

Where the phone's GPU cannot run the renderer, and for Android 8 and later
when a virtual phone's GPU rendering is off, the renderer runs on
SwiftShader's OpenGL ES, which draws with the CPU. Android 8's
surfaceflinger needs OpenGL ES 2, which the guest's own software renderer
(`libGLES_android`) does not have, so without it those guests could not
draw at all without the GPU.

- The source: SwiftShader at `4c0f888d` (March 2021), the last version
  with its OpenGL ES 1 and 2 libraries (it removed them in April 2021). Its
  JIT is LLVM 10, which generates arm64 code. `nb.py build` fetches it into
  `build/ext/swiftshader` (a partial clone), applies
  `swiftshader-patches/`, builds `libEGL_swiftshader.so`,
  `libGLESv2_swiftshader.so` and `libGLES_CM_swiftshader.so` with the
  SDK's CMake and the NDK (the first build takes a few minutes), strips
  them and packages them in the APK. The OpenGL ES 1 library is packaged
  as `libGLESv1_CM_swiftshader.so`, the name SwiftShader's EGL looks for on
  Android. About 62 MB in all: each OpenGL ES library carries its own LLVM.
- The patches: the NDK build draws into an `ANativeWindow` with
  `ANativeWindow_lock` and needs no platform headers (0001), and maps its
  JIT code as plain anonymous memory, since an app may not execute a memfd
  (0002; it crashed on the first draw). Its window code never posted a frame
  in an NDK build and left the window locked, so the display stayed black
  (0003). `guest uitest` had not shown it: it reads the renderer's frame, not
  the phone's screen.
- The choice: `VmService` starts the renderer on the phone's GPU when the
  setting allows it; if that fails, or the setting is off and the guest is
  Android 8 or later, it starts it with `ANDROID_EGL_LIB`,
  `ANDROID_GLESv2_LIB` and `ANDROID_GLESv1_LIB` pointing at SwiftShader's
  libraries (`libOpenGLESDispatch` reads them). One of the two for the
  life of the `:vm` process. The status shows such a guest as rendering in
  software. Debuggable builds take the CPU when the container has a
  `renderer-cpu` file (`nb.py guest boot --gpu --cpu-renderer`).
- Color buffers: on the GPU they are `AHardwareBuffer`s; SwiftShader's EGL
  makes no images of those, so there a texture keeps its own storage and
  the image is made from the texture (`ColorBuffer.cpp`, `nbBackTexture`),
  as in the emulator. SwiftShader's textures are ordinary memory, so every
  context sees every write.
- Configs: Android 11's surfaceflinger asks for `EGL_RECORDABLE_ANDROID`
  and `EGL_FRAMEBUFFER_TARGET_ANDROID`, which SwiftShader matches on no
  pbuffer config (guest surfaces are host pbuffers), and gave up. A
  `chooseConfig` that matches nothing is asked again without the two
  (`FbConfig.cpp`); on the GPU nothing changes.
- Result on the F3 (2026-12-07): Nestbox's own Android 9 ROM with GPU
  rendering off boots to the launcher and draws it; `guest uitest` passes
  7 of 7, at least 15 frames per second while a list scrolls at 1080x2400.
  Google's Android 11, 12 and 13 images boot to the launcher on it too.

## On the GPU through ANGLE

On a Mali GPU, the phone's OpenGL ES driver draws the guest's layers wrongly
(striped or black layers, the wallpaper hidden at boot). That was seen for
guests from Android 4.4 to 13 on the Mali-G720: Android 4.4 black and
flickering, 5.1 with the launcher crashing, 7.1 faded then black, 11 with a
black wallpaper and a striped status bar, 12 and 13 with a hidden wallpaper.
There the renderer draws through ANGLE on Vulkan instead, for any guest's
Android version.

- The source: ANGLE at `1166eec4` (March 2025), the revision the Redmi
  K70 Ultra (Mali-G720) ships, so the same build was first tried against
  the phone's own libraries. ANGLE's Android build needs Chromium's
  toolchain (`depot_tools`: `gclient`, `gn`, `autoninja`) and Linux only,
  so `tools/nb.py build` runs `build_angle()` on a Linux host: `fetch
  angle` into `build/ext/angle`, `gclient sync` for the revision's DEPS,
  then GN with `target_os="android" target_cpu="arm64" is_component_build=false
  is_debug=false angle_enable_vulkan=true` and Ninja for `libEGL`,
  `libGLESv2` and `libGLESv1_CM`. The Android output names get the
  `_angle` suffix: `libEGL_angle.so`, `libGLESv2_angle.so` and
  `libGLESv1_CM_angle.so`. They are stripped and copied to
  `build/angle-arm64/`, then packaged in the APK like SwiftShader's
  libraries. The first build is slow (the DEPS checkout takes most of it).
  A host that is not Linux cannot run ANGLE's build; it can still package
  the stripped libraries left by a Linux build. `build/angle-arm64/stamp`
  records the ANGLE commit and GN arguments the libraries were built from:
  for another commit it checks the source out at `ANGLE_COMMIT` again and
  runs `gclient sync` and `gn gen`; for other GN arguments it runs `gn gen`
  again. Either way it then builds from source.
- CI: `ci.yml` builds them on Ubuntu as part of `nb.py build`, with
  `build/angle-arm64` cached under a key made from `ANGLE_COMMIT` and the
  GN arguments (`nb.angle_cache_key`): another commit or argument set is
  a cache miss and builds from source. `release.yml` has no cache and
  always builds ANGLE from source. Both pin depot_tools to
  `f16280dcfa3b87960a46ddd57f019f0f6a66c683` and set
  `DEPOT_TOOLS_UPDATE=0`, so it does not update itself.
- The choice: `VmService` asks for ANGLE only with the GPU, on a Mali GPU,
  and when the per-phone setting `angle` is on
  (default on). `Renderer.start(angle=true)` sets `ANDROID_EGL_LIB`,
  `ANDROID_GLESv2_LIB`, `ANDROID_GLESv1_LIB` and
  `ANGLE_DEFAULT_PLATFORM=vulkan`; the app's own library directory is
  searched first, then `/system/lib64`, `/system_ext/lib64`,
  `/product/lib64`, `/vendor/lib64`, `/odm/lib64`. When ANGLE cannot be
  loaded or started, the phone's own GL driver is tried before the start
  fails and SwiftShader comes after that. `Renderer.fits` keeps one driver
  for the life of the `:vm` process and accepts a slot where ANGLE was
  asked for and failed.
- Result on the Redmi K70 Ultra (Android 16, guest Android 13, 1220x2712):
  the home screen draws, 1080p video plays, and Shattered Pixel Dungeon
  4.0.4 runs. The log says `rendering with the GPU (ANGLE)`, and the
  renderer reports ANGLE on Vulkan, Mali-G720-Immortalis MC12.

## Screenshots (card G11)

`VmService`'s `SHOT` action (debuggable builds) sets the post callback for
one frame: the renderer reads back the color buffer the guest posted last
(reposting it when no display is attached) and writes
`<container>/renderer-shot.raw`: width, height and the emulator's row
direction as three int32, then RGBA rows, top row first. `nb.py guest
screenshot` and the UI tests use it in GPU mode. The guest's own
`screencap` works on 7.1 only: from Android 9 its gralloc reads nothing
back and the picture is black.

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
- (Fixed 2026-12-13: every guest app start kept 20-27 MB of GPU memory.
  Android 4.4 to 10's gralloc opens a reference to each buffer in every
  process the buffer reaches (`registerBuffer`, `rcOpenColorBuffer`) and
  closes it in `unregisterBuffer`, which a process that is killed never
  calls; surfaceflinger's own close then left the count at one. After
  about twenty starts the F3's low-memory killer stopped the virtual
  phone. (Android 11 and later also close buffers through the refcount
  pipe, `nb-supervisor/src/gfpipe.rs`; the two work together, because a
  close from a process without a reference takes one of another
  process's.) Now references are counted per process
  and released when it is gone; 15 starts of hello32 on 7.1 kept the
  `:vm` process's `gpumem_mapped` at 79 MB, 3 or 4 buffers freed per
  start.)
- (Fixed 2026-12-31: a game that asks for an OpenGL ES 3 uniform block
  (`glGetUniformBlockIndex`) without looking at the version stood still
  with a black window: the decoders do not know the command, and the guest
  waits for its answer. The decoder knows it now, as all of OpenGL ES 3.
  OpenGL ES 3's vertex array objects, which a game
  engine uses on an ES 2 context too, stopped a game in the same way; they
  now do what the ES 2 extension's calls do (`gles2.in`, opcodes 2256 to
  2259), and the guards against arrays without data follow the bound
  object. Any other unknown command is logged once per
  connection: `unknown command N`, numbers as in the guest's
  `gl2_opcodes.h`.)
- (Fixed 2026-12-31 in the source, Android 9's next ROM build: about 21 MB
  of GPU memory for each app start, a context that system_server destroys
  while it is current; `guest/patches/device_goldfish/deadcontext.py`. The
  log line `guests hold N contexts, ...` shows such leaks.)
- (Fixed 2026-12-31: on Android 9 every time the screen turned off kept a
  window of its size, about 11 MB. The guest's EGL library forgets a surface
  that is destroyed while it is current. nb-run patches the library of the
  ROMs so far at boot (`EGL9_PATCHES`), later ones have
  `guest/patches/device_goldfish/pendingsurface.py`.)
- (Fixed 2026-12-31: every app start still kept a few color buffers, and
  a guest that stopped kept all of its graphics memory. A window that a
  dying process left behind gave up a reference it never had; after the
  refcount pipe's own close that took the count below 0, and the buffer
  stayed for ever. And what dead processes left was only looked for when
  the next connection came: now a thread does it after each connection
  that ends (`cleanUp` in `nb/nb_render.cpp`). Each connection also left
  one descriptor open in the app (`Renderer.kt`). Twelve starts and stops
  of one app on 12: 232 to 198 buffers, and none once the guest stopped.
  A context's textures of windows that are gone (`RenderContext::
  imageTexture`) now go when its next window comes, not only when there
  are 8.)
- (Fixed 2026-12-31: on Android 11 and later buffers stayed for ever once
  the phone's process ids had wrapped, 27 of them after 28 apps. The
  refcount pipe's close comes from the supervisor, which holds no
  reference itself, and took one from the process with the lowest id. That
  is the allocator until ids start again from the bottom; then it was the
  app that was just killed, and the allocator's stayed. It now takes the
  creator's (`FrameBuffer::dropRef_locked`). `guests hold ...` in the log
  names the processes with their buffers.)
- (Fixed 2026-12-15: the guest's own screenshots were black from Android 9
  on, and Recents had no thumbnails. The allocator service frees each
  buffer it hands to SurfaceFlinger, and its close could reach the
  renderer before SurfaceFlinger's open; a closed buffer now waits 2 s
  for an open, display-input.md section 9.4. 9 and 13 checked on the F3;
  15 app starts on 7.1 kept `gpumem_mapped` at 79 MB.)
- (Not seen since 2026-11-30: the guest's Gallery logged `GL error: 1282`
  while drawing. Checked 2026-12-14 with `-PnbGlErrors` on 7.1 and 4.4:
  no GL error. Most likely the failed per-frame copy above, which left
  `GL_INVALID_OPERATION` for the guest's next `glGetError`; card G12.)
- (Fixed 2026-12-31: on Android 11 a window that software draws kept its old
  picture where only a part was drawn anew. The mapper sends such a part
  alone, and the patched encoder dropped its place (`UPDATE64_11` in
  `nb-run.rs`, and the same in the 32-bit library's patch). And 16-bit buffers read back as black: the driver does not
  know the format the guest names. Test: `testapps/misbehave`, `part` and
  `part16`.)
- Android 12 and 13, with OpenGL ES 3: a program that reads a buffer by
  mapping it, copies into it with `glCopyBufferSubData` and maps it again gets
  the old content. The guest's library keeps the first copy and does not
  notice this one change (`glReadPixels`, transform feedback and
  `glBufferSubData` are fine). Nor does it when a second part of a buffer is
  read. Fixed in the ROMs built from 2026-12-31
  (`guest/patches/device_goldfish/hostmap.py`); on older ones checks 27 and
  28 of `nb.py guest cprog es3` fail.
- No vsync from the host.
