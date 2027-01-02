# SP7a — Display and input (software path)

Status: implemented for M4 (2026-11-26).
Code: `runtime/nb-abi/src/devipc.rs` (constants and structs),
`runtime/nb-shim/src/fbdev.rs`, `runtime/nb-shim/src/dev.rs`,
`runtime/nb-supervisor/src/devhub.rs`, `inputenc.rs`, `hostcli.rs`,
`app/src/main/java/org/nestbox/app/GuestLink.kt`, `DisplayActivity.kt`,
`InputEncoder.kt`.

This is the path that exists: the guest renders in software into an
emulated framebuffer, and the app shows that memory. The GPU path of the
original plan (cards S6, G2–G4) would replace the display half and keep
the input half.

## 1. Parts

```
guest surfaceflinger ──mmap──► framebuffer memfd ◄──mmap── app DisplayActivity
        │ FBIOPUT_VSCREENINFO            ▲ owns                   │ touch, keys
        ▼ (shim writes the trailer)      │                        ▼
guest EventHub ◄── run/dev ───────── supervisor ◄──────────── run/host
   reads /dev/input/event0            (DevHub)
```

The supervisor creates the memfd at start. Nothing but pixels and input
events crosses between the app and the guest. How the app's UI process and
its `:vm` process (renderer, guest lifecycle) talk is host-ipc.md.

## 2. Framebuffer memfd

Name `nb-fb0`. Layout, for the container's mode W×H (section 10):

| Offset | Size | Content |
|---|---|---|
| 0 | W·H·4 | screen 0, rows top to bottom, pixels R, G, B, X |
| W·H·4 | W·H·4 | screen 1 |
| `smem_len` = 2·W·H·4 rounded up to 4096 | 4096 | trailer page |

Trailer (`FbTrailer`, little-endian):

| Offset | Type | Field |
|---|---|---|
| 0 | u32 | `yoffset`: first line of the front screen, 0 or H |
| 4 | u32 | `frames`: page flips so far, wraps |

The shim writes the trailer on every `FBIOPUT_VSCREENINFO` or
`FBIOPAN_DISPLAY` (syscalls.md section 15.1). Only surfaceflinger flips.
A reader copies the front screen when `frames` has changed. It may see a
torn frame if the guest flips twice during the copy; with a 2 ms copy and
a guest that flips at most 60 times a second this has not been observed.

The fourth byte of a pixel is padding. Readers must not treat it as alpha.
The guest leaves it at 0; the app's display clears its canvas to black
before drawing each frame, because the phone's hardware canvas blended
the bitmap by that byte even though it was marked opaque.

## 3. `run/dev`: shim to supervisor

`SOCK_SEQPACKET`. The first packet from the shim names the device.

| First packet | Then |
|---|---|
| `fb0` | the supervisor answers `FbInfo` with the memfd as `SCM_RIGHTS` and closes. The shim returns that descriptor from `open("/dev/graphics/fb0")` |
| `input0:64`, `input0:32` | the connection is a reader of the input device, with 24-byte or 16-byte `struct input_event`. The shim returns the socket itself from `open("/dev/input/event0")` |
| anything else | closed |

`FbInfo` (16 bytes, little-endian): `magic` = `0x3142464e`, `width`,
`height`, `smem_len`.

Without a supervisor (a command started with `nb-run run` and no booted
guest) `/dev/input/event0` does not exist and each open of the framebuffer
gets a private memfd.

## 4. `run/host`: app to supervisor

`SOCK_SEQPACKET`. On connect the supervisor sends `FbInfo` with the memfd
as `SCM_RIGHTS`. Any number of clients may be connected.

Every packet from the client is a sequence of 8-byte events:

| Offset | Type | Field |
|---|---|---|
| 0 | u16 | Linux event type |
| 2 | u16 | code |
| 4 | i32 | value |

A packet should hold whole reports (ending in `EV_SYN`/`SYN_REPORT`).
The supervisor reads everything a client has sent, stamps all of it with
one `CLOCK_MONOTONIC` time and sends it to every reader of the input
device, at most 64 events per packet.

The kernel queues only about ten packets on a connected `SOCK_SEQPACKET`
socket. Towards a reader whose queue is full the supervisor waits, up to
200 ms in total, and then drops the reader's connection: a lost report can
be the one that lifts a finger. Clients block in `send` when the
supervisor's queue is full; the app sends from a thread of its own.

## 5. The input device

One device, `nestbox-input`, bus `BUS_VIRTUAL`, vendor `0x4e42`, product 1.
Property `INPUT_PROP_DIRECT`. The guest classifies it as a multi-touch
touch screen and a keyboard, internal, with the `Generic.kl` key layout.

| Axis | Range |
|---|---|
| `ABS_MT_SLOT` | 0–9 |
| `ABS_MT_TRACKING_ID` | 0–65535 |
| `ABS_MT_POSITION_X` | 0–W−1 |
| `ABS_MT_POSITION_Y` | 0–H−1 |
| `ABS_MT_TOUCH_MAJOR`, `ABS_MT_PRESSURE` | 0–255 |

Keys: `BTN_TOUCH`, `KEY_BACK` (158), `KEY_HOMEPAGE` (172, Android HOME),
`KEY_APPSELECT` (580, APP_SWITCH), `KEY_MENU` (139), `KEY_POWER` (116),
`KEY_VOLUMEUP` (115), `KEY_VOLUMEDOWN` (114), and since card X3 a full PC
keyboard (Linux key codes 1–88, 96–111, 125–126; clipboard-keyboard.md).

Touch reports use multitouch protocol B:

- finger down: `ABS_MT_SLOT`, `ABS_MT_TRACKING_ID` (new id), position,
  `ABS_MT_TOUCH_MAJOR` 8, `ABS_MT_PRESSURE` 128; `BTN_TOUCH` 1 if it is the
  first finger; `SYN_REPORT`
- move: `ABS_MT_SLOT` and the axes that changed; `SYN_REPORT`
- finger up: `ABS_MT_SLOT`, `ABS_MT_TRACKING_ID` −1; `BTN_TOUCH` 0 if it
  was the last finger; `SYN_REPORT`

Two encoders produce them: `InputEncoder.kt` (the app; unit test
`InputEncoderTest`) and `inputenc.rs` (`nb-run input`; unit tests in the
file).

### 5.1 ioctls (shim, `dev.rs`)

Every `ioctl` whose request has type `'E'` is trapped (a masked compare in
the seccomp filter, `Cond::ArgMaskEq`); on a descriptor that is not a
connection to `run/dev` it is passed to the kernel.

| Request | Answer |
|---|---|
| `EVIOCGVERSION` | `0x010001` |
| `EVIOCGID` | bus 6, vendor `0x4e42`, product 1, version 1 |
| `EVIOCGNAME` | `nestbox-input` |
| `EVIOCGPHYS`, `EVIOCGUNIQ` | `ENOENT` |
| `EVIOCGPROP` | bit `INPUT_PROP_DIRECT` |
| `EVIOCGBIT(0)` | `EV_SYN`, `EV_KEY`, `EV_ABS` |
| `EVIOCGBIT(EV_KEY)`, `EVIOCGBIT(EV_ABS)` | the keys and axes above |
| `EVIOCGBIT(other)`, `EVIOCGKEY`, `EVIOCGLED`, `EVIOCGSND`, `EVIOCGSW` | all zero |
| `EVIOCGABS(axis)` | minimum 0, maximum from the table, the rest 0 |
| `EVIOCGRAB`, `EVIOCREVOKE`, `EVIOCSCLOCKID` | 0 (the clock is always monotonic) |
| any other write request | `EINVAL` |

`read`, `poll` and `epoll` are the socket's own. What the guest writes to
the device is read and dropped by the supervisor.

## 6. The app's display

`DisplayActivity` connects in `onStart` and disconnects in `onStop`; the
guest keeps running and drawing meanwhile. Before disconnecting it lifts
all fingers.

A `HandlerThread` with its own `Choreographer` callback checks `frames`
every host vsync. When it changed, the front screen is copied into an
`ARGB_8888` bitmap marked as having no alpha and drawn with a hardware
canvas into the `SurfaceView`, scaled to the largest centred rectangle
with the guest's aspect ratio. Touch positions are mapped back through the
same rectangle and clamped to the guest's screen.

The activity uses the whole phone screen, under the camera cutout too
(`LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS`, the phone's bars hidden and
shown over it with a swipe), so a guest with the phone's own resolution
fills it with no bars. The guest draws its own navigation bar (Back,
Home, Recents): nb-run sets `qemu.hw.mainkeys=0` (section 10). Until
2026-11-26 the app drew these three buttons in a strip beside the guest,
which kept a full-resolution guest from filling the screen. The phone's
own Back and volume keys also go to the guest.

Debuggable builds draw a statistics line (guest flips per second, frames
shown, host time per frame) and log it with tag `Nestbox`.

## 7. Measurements (POCO F3, 2026-11-26)

### 7.1 Both modes

Settings list dragged for 3 s at a time (`nb.py guest swipe ... 3000`),
frames counted with `nb.py guest fps 2` during the drag, CPU with
`tools/cpu_sample.sh` (the app uid's processes, `top` over 2 s). Display
open.

| | Software | GPU |
|---|---|---|
| Guest frames per second | 60 | 60 |
| CPU of guest and app together | 140% of a core | 72% |
| of that: surfaceflinger | 83% | 13% |
| of that: the app (display copy, or renderer) | not measured | 28% |
| Idle CPU (Settings open, no input) | 1% | 2% |

### 7.2 Software mode, first measurements

| What | Result |
|---|---|
| Host cost per shown frame (copy and draw) | 2–3 ms |
| Scrolling the guest's Settings list | 58–60 flips per second |
| Opening the launcher's app drawer | 48 flips per second |
| Idle screen | 0 flips: nothing is copied or drawn |
| Touch, guest side | reports arrive 16 ms apart, as sent |

## 8. Not done

- The mode is set per container at start (section 10); no resize while
  running. (Rotation: section 11.)
- No vsync from the host: the guest's surfaceflinger runs its own 60 Hz
  timer, so guest and host frames beat against each other. ROMs of Android 4.4
  to 7.1 from release 0.7.0 follow the phone instead (section 8.1), and
  those of Android 9 to 13 built since 2026-12-30.
- In software mode the guest has OpenGL ES 1 only; its Gallery crashes at
  start. GPU mode (section 9) is the default from the app.
- No pointer devices (mouse, stylus), no physical keyboard, no IME bridge.

### 8.1 The phone's frame times

While a guest is shown, `HostVsync` in the app writes the display's timing
twice a second to `root/dev/nbvsync`, 24 bytes, little-endian:

| Offset | Type | What |
|---|---|---|
| 0 | u32 | `NBVS` |
| 4 | u32 | sequence number, odd while it is being written |
| 8 | s64 | the time of one of the phone's frames (`CLOCK_MONOTONIC`, ns) |
| 16 | s64 | the guest's period in ns: a whole number of the phone's periods |

The period is measured between frames half a second apart, because a display
does not run at exactly the rate it names. The guest's screen has 60 Hz: at
120 Hz its period is two of the phone's, and where no whole number comes
within 5% (90, 144 Hz) nothing is written.

The ROM's `VSyncThread` (`guest/patches/frameworks_native/vsync.py`) puts its
ticks on time + n * period. It keeps its own 60 Hz without the file, or when
the file is more than 5 s old. `TARGET_RUNNING_WITHOUT_SYNC_FRAMEWORK` makes
surfaceflinger listen to the ticks for as long as frames are shown. Without
it, surfaceflinger stops listening once it knows the rate, and has no fences
to notice a drift with.

Measured on the F3 on 2026-12-29 (4.4, an animation at 60 frames a second,
20 s each way): the phone's "60 Hz" mode runs at 60.5 Hz. With the guest's own
60 Hz, 0.6 frames a second stay on the screen for two periods, as the
difference in rate predicts; with the phone's times, none do.

Android 9 has a hardware composer, the emulator's
(`device/generic/goldfish/hwcomposer`), whose own thread makes the ticks. It
slept for 1/60 s after each one, so it was slower than 60 Hz.
`guest/patches/device_goldfish/hwcvsync.py` gives it the same phone's times,
and without them a 60 Hz clock that loses nothing. The composer returns no
present fences, so Android 9 needs `TARGET_RUNNING_WITHOUT_SYNC_FRAMEWORK`
too. Measured on the F3 on 2026-12-30, the same animation:

| Android 9 | Frames shown for two periods, a second |
|---|---|
| the emulator's composer | 1.21 |
| patched, without the phone's times | 0.52 |
| patched, with the phone's times | 0 |

Opening and closing the app list four times (four rounds each): 11 to 17
pictures a round stayed for two periods with the emulator's composer, 3 to 5
with the patched one.

These were test builds of the two files in an existing virtual phone. The
whole ROM, built the same day, has 0 to 0.03 (three runs of 30 s). An app's own `dumpsys gfxinfo` does not show the difference: it
times the drawing, not when the picture reaches the screen.

Android 11 to 13 have a newer composer
(`device/generic/goldfish-opengl/system/hwc2`), which kept an exact 60 Hz of
its own. The same script patches it. SurfaceFlinger is also newer: it learns
the rate from six ticks and then stops listening. The property that took the
place of the flag, `ro.surface_flinger.running_without_sync_framework`, makes
it worse there (Android 13: 1.29 late frames a second), because surfaceflinger
forgets the rate each time it starts to listen again, several times a second.
Instead `guest/patches/frameworks_native/keeplistening.py` lets it go on
listening until 750 ms after an app last asked for a frame.

About half of the late frames of these versions had another cause, in the
runtime. Their `qemu_pipe_open` opens the pipe with `O_NONBLOCK` and answers
`EAGAIN` by trying again at once. A guest thread that waited for the renderer
so kept a core busy, at a higher priority than the renderer's threads, and
about once a second something waited 10 to 45 ms for one of them. nb-shim now
ignores `O_NONBLOCK` when the pipe is opened (`gfpipe.rs`). This comes with
the app and needs no new ROM.

Measured on the F3 on 2026-12-30, the same animation, frames shown for two
periods, a second (one to three runs):

| Android | before | pipe fix, 0.7.0 ROM | all of it |
|---|---|---|---|
| 11 | 0.94 | 0.50-0.51 | 0-0.07 |
| 12 | 0.65 | 0.50-0.57 | 0 |
| 13 | 1.16 | 0.54 | 0 |

In "all of it" the composer's ticks were changed by a small library around it
and surfaceflinger's condition in the binary, in existing virtual phones. The
ROMs built from the source patches the same day have none in 11, 12 and 13
(three runs of 20 to 25 s each). A picture is ready about 40 ms before it is
shown there; that did not get shorter.

To measure it, read `dumpsys SurfaceFlinger --latency` of the guest's surface
at least twice a second: it keeps about one second of frames, and those missed
between two readings look like late ones. The guest maps the file once, so to
switch it off for a comparison move it away and back; a new file in its place
is not seen until the guest starts again.

## 9. GPU rendering

Code: `renderer/` (see its README), `runtime/nb-supervisor/src/gfpipe.rs`,
`app/src/main/java/org/nestbox/app/Renderer.kt`.

```
guest process ── libGLESv2_emulation ──► /dev/goldfish_pipe "pipe:opengles"
                                              │ stream socket
                              supervisor ─────┤ names the service, then hands
                                              │ the socket over (SCM_RIGHTS)
:vm process: Renderer ◄── run/gl ─────────────┘
   one thread per guest connection decodes GLES 1/2 and render-control
   calls onto the phone's GPU; posted frames go to the display Surface
```

### 9.1 Choosing the mode

`nb-run run --boot --gpu` puts `qemu.gles=1` on the guest's kernel command
line (`ro.kernel.qemu.gles`), which makes the guest's EGL loader pick the
emulation libraries and `gralloc.ranchu` use host color buffers. Without
the flag the guest renders in software as in sections 2 to 6.

`VmService` passes `--gpu` unless the start asks for `gpu=false` or
`Renderer.start` fails. The service's status (`VmStatus.gpu`, host-ipc.md)
says which mode a running guest uses. The display's Surface reaches the
renderer in the `:vm` process through `IVmService.attachSurface`.

On a Mali GPU (the GL vendor/renderer string of the phone's GL, read in a
throw-away EGL context, contains "Mali") the renderer can draw through ANGLE
on Vulkan instead of the phone's OpenGL ES driver, which draws the guest's
layers wrongly there: striped or black layers and a hidden wallpaper at boot
(Redmi K70 Ultra, Mali-G720). That was seen for guests from Android 4.4 to
11: Android 4.4 black and flickering, Android 5.1 with the launcher crashing,
Android 7.1 faded then black, Android 11 with a black wallpaper and striped
status bar, Android 12 and 13 with a hidden wallpaper. ANGLE on Vulkan drew
each of them correctly, so the rule does not depend on the guest's Android
version.
The per-phone setting `angle` (default on; settings-logs.md) allows it.
ANGLE is built from source at a pinned revision (`tools/nb.py`'s
`build_angle()`; renderer/README.md) and packaged in the APK, so the phone
does not need to ship it: `libEGL_angle.so`, `libGLESv2_angle.so` and
`libGLESv1_CM_angle.so` are in the app's own library directory.
`Renderer.start(angle=true)` points `ANDROID_EGL_LIB`,
`ANDROID_GLESv2_LIB` and `ANDROID_GLESv1_LIB` at those and
`ANGLE_DEFAULT_PLATFORM` at `vulkan`. The first directory with all three
among the app's own library directory, `/system/lib64`, `/system_ext/lib64`,
`/product/lib64`, `/vendor/lib64` and `/odm/lib64` is used (the app's own
comes first, so a phone's copy is only a fallback); when ANGLE cannot be
loaded or started the phone's own GL driver is tried before the start
fails (then SwiftShader, as above). Other GPUs and virtual phones with ANGLE
turned off keep the phone's GL driver.
Turning the GPU off still selects software rendering.
The choice of driver is per `:vm` process, like the GPU/CPU choice:
`Renderer.fits` lets a start take a slot whose renderer already runs on the
driver it asks for, or where ANGLE was asked for and failed. The log says
`rendering with the GPU (ANGLE)` or `the GPU`.

### 9.2 `run/gl`

`SOCK_SEQPACKET`, one client: the renderer (a new connection replaces the
old one). The renderer sends nothing. For each guest connection to the
pipe service `opengles` the supervisor sends a one-byte packet with the
connection's descriptor as `SCM_RIGHTS` and closes its own copy; guest and
renderer then talk directly over that stream socket. Connections that
arrive before the renderer has connected wait in a queue, so the order of
starting the two does not matter.

The supervisor reads the service name and not a byte more: what follows
(four bytes of client flags, then the command stream) belongs to the
renderer.

### 9.3 In the app

`Renderer.start(width, height)` loads `libnbrender.so` and creates the
renderer's framebuffer (an EGL display and a pbuffer context on the
phone's GPU) once per process. It is called before every guest start,
and when the renderer runs already it only sets the display size the next
guest reads (`FrameBuffer::setDisplaySize`): the renderer outlives a guest,
and the next virtual phone may have another screen size. (Until
2026-11-27 the first guest's size stayed for the whole process, so a phone
started after another of a different size rendered at the old size,
stretched to the new screen.) `Renderer.connect(run/gl)` starts the
thread that receives guest connections; each is passed to
`nativeAddClient`, which serves it on a thread of its own until the guest
closes it.

`DisplayActivity` gives the renderer its `SurfaceView`'s `Surface` when
the surface exists and takes it away when it is destroyed. The guest keeps
rendering either way; a new surface gets the last posted frame at once.
The surface view has the guest's aspect ratio and the renderer scales the
guest's frame to the surface's own size, so the picture is at the phone's
resolution scaled from 720×1280.

Input is unchanged (sections 4 and 5).

The renderer counts posted frames in the framebuffer trailer (section 2),
which it maps through the supervisor's `host` socket like the display
does. Tools that count frames work in both modes.

### 9.4 Color buffers of processes that die

A guest process holds references to the color buffers it uses: Android
4.4 to 10's gralloc opens one (`rcOpenColorBuffer`) in every process a
buffer reaches and closes it in `unregisterBuffer`, which a killed process
never calls. The renderer counts references per guest process: each
connection's process is its socket's peer (`SO_PEERCRED`; the shim
connects from inside the guest process), and each render thread carries
that pid. A close from a process without a reference to the buffer (the
supervisor's `refcount` connection, a window surface drained on exit)
takes one of another process's, so the counts per process always add up
to the buffer's count. When a guest connection arrives, processes that
hold references, have no connection left and are gone (no `/proc` entry,
a zombie, or a later process under the pid) lose those references.
Without this, every app start on 7.1 kept 20-27 MB of GPU memory
(2026-12-13).

A buffer whose last reference goes stays for 2 s, and an open in that time
takes it back (2026-12-15; the emulator's host waits too). A process that
hands a buffer to another frees its own reference as soon as the receiver
has the buffer, and that close can reach the renderer before the
receiver's open, which travels on another connection. Android 9's
allocator service does this for every buffer SurfaceFlinger allocates, so
the guest's screenshots (`screencap`, Recents thumbnails) found their
buffer gone and were black from Android 9 on; 4.4's SurfaceFlinger does
the same for its screenshots (rom-build.md, `gralloc44.py`). Closed
buffers are freed on the next create, open, close or posted frame.

### 9.5 What the guest is told

GL version `OpenGL ES 2.0` (or `OpenGL ES-CM 1.1`; `OpenGL ES 3.0` where
section 9.8 offers it), a whitelist of GL
extensions, EGL 1.4 with `EGL_KHR_image_base` and
`EGL_KHR_gl_texture_2D_image`, 320 dpi, 60 Hz. The reasons are in
`renderer/README.md`. The 320 dpi no longer decides the guest's density:
`qemu.sf.lcd_density` (section 10) overrides it.

Android 9 is also told `ANDROID_EMU_gles_no_host_error` (2026-12-28, issue
21). Its libhwui is built with `hwui_enable_opengl_validation`, as in AOSP:
after every GL call it calls `glGetError`, about 190 times a frame, and each
was a round trip to the renderer. With this feature the guest's
`libGLESv2_enc` answers from the errors it finds itself. Scrolling Settings
on the F3, two runs each on one running guest:

| | without | with |
|---|---|---|
| median frame | 26, 26 ms | 12, 16 ms |
| janky frames | 99, 99% | 31, 49% |

An app on Android 9 then does not see errors that only the phone's driver
finds. Android 13's library does not know the feature, and Android 11's
libhwui asks once a frame and got no faster, so no other version is told.

### 9.6 Not done

Vsync from the host; screenshots and the UI test's drawer check in this
mode (card G11); GLES 1 (G9); GLES 3.1 and later; parallel decoding (G14).

### 9.7 The end of a frame

The guest's EGL ends each frame, and `eglCreateSyncKHR`, with a `glFinish`
that waits for the renderer's answer: without the emulator's native sync it
has no other way to know that the buffer it hands on is drawn. The renderer
did what it was asked and waited for the GPU, with the lock of all render
threads held. A frame of one program so stopped the compositor and every
other program for as long as the GPU took (1.9 ms on average for the
compositor's own frames on the F3).

Every user of a buffer is a GL context of the renderer's process, so the
order can be left to the GPU (2026-12-28, `FrameFence.cpp`):

- `glFinish` leaves an EGL fence behind the context's drawing, submits both
  and answers. So does the renderer after each copy into a color buffer and
  after showing one.
- Before a render thread decodes what has arrived, its context waits for all
  fences of other contexts it has not waited for yet (`eglWaitSyncKHR`: the
  GPU waits, not the thread). So do the renderer's own two contexts. A program
  learns of a buffer only after the answer to its `glFinish`, so the fence is
  always there in time.
- At most 16 fences are kept. The oldest is waited for before a seventeenth
  is added, so no program gets far ahead of the GPU.
- Without `EGL_KHR_fence_sync` and `EGL_KHR_wait_sync`, or in a context that
  gets no fence, `glFinish` is one again.

A program that times its drawing with `glFinish` now measures the time to
submit it.

Android 9 on the F3, one running guest, the two ways in turn, three times
each (scrolling Settings; the third column is the slowest tenth of frames):

| | late frames | 90th percentile |
|---|---|---|
| waiting | 13, 33, 27% | 18, 20, 20 ms |
| fences | 1.8, 2.4, 0.5% | 12, 13, 13 ms |

Opening and closing the app list there runs at the display's 60 Hz either
way. Android 11 and 13 changed little (two runs each: late frames in the app
list 71-73 to 67-71% on 11, 14-20 to 12-16% on 13).

### 9.8 OpenGL ES 3 (2026-12-31)

Android 9 to 13's guest library (`libGLESv2_emulation`) carries all of
OpenGL ES 3.0 and 3.1, and uses it if the renderer's extension list has
`ANDROID_EMU_gles_max_version_3_0`. Android 4.4 to 7.1's does not know the
commands. So `Renderer.setGuestApi` offers ES 3 from API level 28 on, if the
phone's driver can make an ES 3 context. No ROM change is needed.

With the offer:

- the guest makes every GLES 2 context a GLES 3 one, as phones do, also the
  UI toolkit's and the compositor's;
- `glGetString` says `OpenGL ES 3.0` and `OpenGL ES GLSL ES 3.00` in such a
  context, and the whitelist also lets float color buffers, anisotropic
  filtering, ASTC and `GL_OES_EGL_image_external_essl3` through;
- the EGL configs keep `EGL_OPENGL_ES3_BIT_KHR`;
- `ro.opengles.version` is 196608, which apps read as
  `reqGlEsVersion`: `nb-run --gles3` puts `qemu.opengles.version` (Android 9
  to 11's init reads it) and `androidboot.opengles.version` (later ones) on
  the guest's kernel command line.

No program binaries are offered (`GL_NUM_PROGRAM_BINARY_FORMATS` is 0, which
ES 3 allows). The guest's library does not learn from `glProgramBinary` that
the program is linked, and then refuses to look up its uniforms: an app that
keeps its shaders this way drew nothing from its second start.

A `no-gles3` file in the container turns the offer off in debuggable builds,
to compare. The test is `nb.py guest cprog es3`, also with `--arm32`: 28
checks against known pixels.

## 10. Display mode (card K8)

Each container has its own mode, `nb_abi::devipc::Display`: width and
height (even, 320–4096 pixels) and density (120–640 dpi). It is `display`
in `container.json` (container-layout.md section 2), chosen when a
virtual phone is created and changeable in its settings
(settings-logs.md). The app offers:

- this phone's own screen, upright, at the density in use (so the user's
  display size setting counts; odd sides made even), when it is within
  the limits above (`Library.Screen.host`). It is listed first, marked
  "recommended", and preselected for a new virtual phone. On the POCO F3
  that is 1080 × 2400 at 396 dpi (physical density 440, display size
  setting larger), which boots and passes `displaytest`;
- 720 × 1280 at 320 dpi (preselected when the phone's own screen is out
  of range; also the mode of a container without one), 1080 × 1920 at
  420, 1080 × 2340 at 440 and 1440 × 2560 at 560.

A virtual phone at the phone's own resolution fills the phone's screen
(section 6); the camera cutout covers a little of the guest's status bar,
as it does for the phone's own full-screen apps.

`VmService` starts the supervisor with `nb-run run --boot --display
WxH@DPI`. Without the option the mode is the default. Then:

| Where | What follows the mode |
|---|---|
| supervisor (`DevHub`) | the framebuffer memfd's size; `FbInfo` to the shim, the app and `nb-run input`/`fbinfo` |
| every guest process (`ProcState.display`) | the shim's `FBIOGET_VSCREENINFO` (size; physical size in mm from the dpi), `FBIOGET_FSCREENINFO` (`smem_len`, line length), the page-flip bound, and the touch axes' maximum (`devipc::input::axis_max`) |
| `<container>/display` | `WxH@DPI` of the running guest, written at boot; a command that joins it (`nb-run run` without `--boot`) reads it, and so does `nb.py` |
| `<container>/default.prop`, bound over the guest's `/default.prop` | the image's file plus `qemu.sf.lcd_density=<dpi>` and `qemu.hw.mainkeys=0` (the guest's own navigation bar, section 6) |
| the app's `:vm` process | the renderer's size (`Renderer.start`), the status's width and height, which `DisplayActivity` lays out by |

Density: Android 7.1's surfaceflinger and the framework's
`DisplayMetrics` both take `qemu.sf.lcd_density` before anything else, so
it sets the density in both rendering modes. Init reads `/default.prop`
before any service starts. The emulator sets the property through its
`qemu-props` service instead (pipe service `qemud:boot-properties`), which
races surfaceflinger; that service still gets "not available".

A changed mode takes effect at the next start. Android lays its apps out
again for the new size; nothing in the guest has to be reset.

Test: `nb.py guest displaytest` against a booted guest of any mode:
`wm size`, `wm density`, the touch axes (`dumpsys input`), the framebuffer
size (software mode), and a tap at the centre of the Settings "Display"
row as located by `uiautomator dump`. Boot a mode from the PC with `nb.py
guest boot --display WxH@DPI` (software mode).

## 11. Rotation (2026-11-30)

Until then the guest's screen was always shown upright as a portrait
screen: an app that wanted landscape (Angry Birds) made the guest rotate
its own display, and the phone showed the result sideways, with the phone's
own bars and keyboard the other way round. Turning the phone only laid the
portrait picture out again.

The guest rotates as on a phone; the app follows it:

```
guest WindowManager ── rotation ──► NestboxDisplay ── files/rotation ──► DisplayActivity
                                    (guest app)                         turns itself, draws
guest user rotation ◄── apply ───── NestboxDisplay ◄── files/request ── the frame turned,
                                                                        maps touches back
                                                       phone turned (auto-rotate on)
```

**NestboxDisplay** (`guest-display/`, `org.nestbox.guest.display`): a
privileged, persistent guest app, copied into
every container's `/system/priv-app` before every boot (`GuestFiles.kt`; on
Android 4.4 as a loose file, because it looks in no folders there, which until
2027-01-02 left 4.4 without rotation;
no ROM builds it in, so Nestbox's own ROMs get it too). In
`/data/data/org.nestbox.guest.display/files` (spelled out: the host
follows no guest symlink such as `/data/user/0`):

| file | written by | content |
|---|---|---|
| `rotation` | NestboxDisplay, when the guest display's rotation changes (`DisplayListener`, and a check every 300 ms) | `0` to `3` (`Surface.ROTATION_*`) |
| `request` | the app, when the phone is turned; NestboxDisplay creates it (mode 0666) so that the host writes into the guest's own file | `0` to `3`, or `-1`; NestboxDisplay reads it every 300 ms and sets `Settings.System.ACCELEROMETER_ROTATION` 0 and `USER_ROTATION` to it (`WRITE_SETTINGS`, granted to a preinstalled app) |

NestboxDisplay also answers for the camera the guest does not have: an app
that asks for a photo or a video (`IMAGE_CAPTURE`, `VIDEO_CAPTURE`...) gets
`RESULT_CANCELED`, and the user reads "This virtual phone has no camera"
(`NoCameraActivity`, 2026-12-26). nb-run hides the system's Camera app, which
crashed (syscalls.md section 13.2). Android 4.4 keeps its own, which opens.

The guest's window manager decides: an app that asks for an orientation
gets it whatever the user rotation is (Angry Birds is landscape, the
Android 5 launcher portrait).

**DisplayActivity** holds the guest's orientation from the moment it
opens (portrait until `rotation` says otherwise), so turning the phone
never turns the activity itself, only asks the guest. (The first version
set it only on a change of the guest's rotation: with an upright guest the
activity turned with the phone and showed the portrait guest small between
black bars.) It reads `rotation` when NestboxDisplay writes it
(`FileObserver`), and every 250 ms, while it shows a guest.
On a change it sets its own requested orientation to the same rotation
(portrait, landscape, reverse portrait, reverse landscape: the phone's
natural orientation is portrait, as the guest's) and shows the guest's
frame, which is in its natural position, turned the way the guest's
display turns it:

- GPU mode: `IVmService.attachSurface(surface, w, h, rotation)` passes
  `(360 - 90 r) mod 360` degrees to the renderer's `setupSubWindow`, whose
  shader turns clockwise;
- software mode: the canvas is turned (`r = 1`: translate to the bottom
  left, rotate -90 degrees) and the bitmap stretched to the turned
  surface;
- layout: turned a quarter, the guest's aspect ratio is swapped;
- touch: a view position `(u, v)` (0 to 1) goes to the guest's natural
  position `(1 - v, u)` for `r = 1`, `(1 - u, 1 - v)` for 2, `(v, 1 - u)`
  for 3: the inverse of what Android's input reader does for each
  rotation.

The activity listens to the phone's orientation sensor
(`OrientationEventListener`) and, when the phone's auto-rotate is on,
writes the matching rotation to `request`: 0 near upright, 3 turned
clockwise (60 to 120 degrees), 1 counterclockwise (240 to 300). Upside
down is left out, as on most phones. With auto-rotate off it asks
nothing and the guest keeps its rotation.

A guest that restarts while the display stays open (stopped and started
again, or restarted by a test) used to leave the display on its last
picture: the activity connects in `onStart`. Its 250 ms tick now also
checks the connection to the supervisor (`GuestLink.isClosed`: the
supervisor sends nothing after its greeting, so a hang-up means its guest
ended) and connects to the running guest again, retrying while it boots.

**No second animation** (2027-01-02). The guest animates its own turn, and for
most of it still shows the old picture. The phone used to turn with its own
animation as soon as the guest's rotation changed: YouTube's page lay on its
side for 0.7 s before the video was upright, and the way back was as bad. In
between, the frame was drawn turned into a surface that still had the old
shape. Now the picture stays where it is on the glass while the phone turns
under it: the window asks for `ROTATION_ANIMATION_JUMPCUT` (`SEAMLESS` is
refused where the navigation bar changes sides: HyperOS with three buttons
then plays the phone's own animation after all); the picture
follows the guest's rotation (`drawn`) in the same layout pass in which the
window gets its new shape, never before; touches are mapped by `drawn` too.
Where the phone does not turn, the picture is turned after 1 s.

Not handled: a guest whose natural screen is landscape (`width > height`,
section 10) is shown as before; a phone whose natural orientation is
landscape (tablets) would turn the wrong way.

Measured on the reference phone (2026-11-30), own Android 5.1 ROM: Angry
Birds turns the phone to landscape and is upright in GPU and software mode
(60 fps), a tap on Play opens the level screen; Home turns it back to
portrait; a request for rotation 1 turns the guest's Settings (two
columns) and the phone with it.

## 12. Preview on the home screen (2026-12-01)

A running virtual phone's card shows its screen, 200 dp high and
turned as the guest is (section 11; `GuestPreview.kt`); a tap opens the
display. In GPU mode the renderer draws into the preview's `TextureView`
(`IVmService.attachSurface`), in software mode a `SoftwarePresenter`
(shared with the display, ten frames a second here) copies the
framebuffer.

The renderer draws on one surface at a time. `attachSurface` returns a
token and `detachSurface(token)` lets go only if that attachment is
still the current one: the display opening over the home screen attaches
before the home screen stops and lets go of its preview, which would
otherwise have left the display blank. The preview lets go when the home
screen stops and attaches again when it starts (a `TextureView` keeps its
surface while hidden).

A stopped virtual phone's card shows its screen as last seen, dimmed,
140 dp high (`LastScreen.kt`): `last-screen.jpg` in its container, at most
640 pixels on the long side. The preview keeps what its `TextureView`
shows when it lets go (the home screen stops, or the guest stops); the
display keeps what its surface shows when it pauses (`PixelCopy`). It
stays in the app's own storage and is deleted with the container.

A chevron on the card shows or hides its screen (`screen-toggle-<id>`;
none when there is nothing to show). A running guest's is shown and a
stopped one's hidden unless the user chose otherwise; a guest starting or
stopping drops that choice, so stopping a guest closes its card.

Measured on the reference phone: the preview runs live in GPU mode
(278×495 surface), hands over to the display and back.

## 13. Menu over the guest (2026-12-17; floating card 2026-12-27)

`DisplayActivity` lays a `ComposeView` over the guest's surface with
Nestbox's menu (`DisplayMenu.kt`, `InPhonePanel.kt`). Closed, it is a small
handle on the left edge (22 x 72 dp), which turns faint after 3 s and can
be dragged up and down; touches anywhere else go through to the guest, as
the Compose view handles only what lands on its own elements. A tap on the
handle opens the one floating card over a dimmed guest, vertically centred
at the left edge. Its text is in resources (`values/strings.xml`, English).

The card has the virtual phone's name at the top and three tabs:

- **System** - Android version and container id (the first row), display
  size and density, rendering mode (phone GPU / ANGLE / SwiftShader), the
  phone's CPU cores and memory, live FPS, guest memory, phone temperature,
  phone model and engine version; buttons Console (back to Nestbox), Back,
  Home, Recents and Stop (after a confirmation), then Volume +, Volume -
  and Power. Recents is left out for Android 4.4, whose `Generic.kl` maps
  no key to APP_SWITCH. Live FPS is sampled while the card is open, even
  with the FPS display off.
- **Apps** - searches the apps on this phone and **Install**s one into the
  running guest. The app's base APK and every split APK (`splitSourceDirs`)
  are copied and installed together in one package-manager session
  (`pm install-create`, `pm install-write` per APK, `pm install-commit`;
  `ApkInstaller.installPhoneApp`), so split apps go in whole. The install
  runs from `DisplayActivity` (a thread of its own, not the card's
  composition): closing the card while it runs does not cancel it, and
  "installing" / "installed" and the result dialog or toast are kept there,
  so reopening the card shows them. The list shows the apps with a launcher
  icon: on Android 11+ package visibility needs the `<intent>` query for
  MAIN/LAUNCHER in the manifest (no `QUERY_ALL_PACKAGES` permission is
  requested).
- **Tools** - the former menu actions: **Install app...** (an APK file
  from the phone), **Capture screen** (a `PixelCopy` of the surface, the
  guest upright and without the panel, saved as a PNG in the phone's
  `Pictures/Nestbox` through MediaStore), **Stats**, the **FPS display**
  switch (off by default; remembered in `FpsHud`), **Settings**, clipboard
  sync (phone -> guest text) and **Guest diagnostics** (the tail of
  `supervisor.log` and `kmsg.log`, with Copy and Reload).

Each action that leaves the card closes it (the FPS display switch keeps it
open). While it is open, the phone's Back key closes it instead of going to
the guest, and every other key goes to the card (the search box), not to
the guest behind it: `DisplayActivity.dispatchKeyEvent` hands it to
`super.dispatchKeyEvent(event)`. A tap beside the card closes it too. The
guest keeps running and drawing behind it.

The **FPS display** (`FpsHud.kt`) is a small dark pill at the top left of
the guest's screen with FPS, frame time and CPU %, sampled once a second
from the guest's frame counter (`GuestLink.frames`) and `VmStats`. It is off
by default and the Tools tab turns it on and off. Tests:
`DisplayMenuTest`.

## 14. Stats (2026-12-17)

A running virtual phone's card on the home screen has a Stats button,
and the menu over its screen (section 13) a Stats item. Both open
`VmStatsDialog`, which reads `VmStats.sample` every 2 s while it is open:

- every process in `/proc` under the slot's process (`:vm`), which tells its
  id and memory itself (`IVmService.pid`, `memoryKb`): a release build's
  processes are not dumpable, so `/proc` (`hidepid=invisible`) hides them
  from each other. Looked up by command line before 2027-01-01, they were
  found in debug builds only, and a release showed no memory and no CPU. The
  guest's processes all run as that uid in the app's SELinux domain, so
  the app may read their `status`, `stat` and `smaps_rollup` (`run-as`
  may not: another domain). Their command line is Nestbox's loader; their
  kernel name (`comm`) is the guest's own (`system_server`, or the last 15
  characters of a package name, shown with "…");
- memory: the guest's processes' PSS summed (RSS where `smaps_rollup`
  cannot be read), `:vm`'s own PSS (the supervisor's services and the GPU
  renderer), and the phone's free memory (`ActivityManager.MemoryInfo`);
- processor: the guest's CPU time between two readings over the elapsed
  time and the phone's cores; a process that started in between counts
  all its time;
- running time: since the guest's oldest process started;
- the five processes using the most memory; the screen, GPU or software
  drawing, and (on the home screen) the virtual phone's storage.

On the home screen the running phone (starting and stopping too) is listed
first under "Running", in a teal card with a border; the others follow
under "Not running". With none running there are no headings.
