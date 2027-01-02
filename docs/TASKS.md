# Nestbox task cards

Read [PLAN.md](PLAN.md) first. Each card is meant to be handed to one model in
one session.

Card format: **ID — title** `[tier]` (depends on) — what to build. *Done when:* the check.

Tiers: `S` small model, `M` mid model or small with review, `L` strong model or human.

Rules for implementers:

- Implement exactly the interface in the named spec. If the spec is wrong or
  incomplete, stop and report; do not improvise across components.
- Every card ships its tests. Off-device tests run with `cargo test` or
  `./gradlew test`. On-device tests run with `python tools/nb.py test <name>`.
- No new dependencies beyond those listed in PLAN.md section 5 without asking.
- Rust: `#![deny(unsafe_op_in_unsafe_fn)]`, every `unsafe` block has a
  `// SAFETY:` comment. Shim and loader are `no_std`, no allocation in the
  signal path.

Repository layout the cards assume:

```
app/                 Kotlin host app (Gradle)
runtime/             Rust workspace
  nb-abi/            shared constants, wire structs (no_std)
  nb-loader/         static userland-exec loader (no_std)
  nb-shim/           syscall shim (no_std)
  nb-binder/         binder broker core (pure logic)
  nb-supervisor/     container lifecycle, device backends
  nb-host/           cdylib for the :vm process (JNI glue)
  nb-testbins/       tiny static guest test programs
renderer/            gfxstream port (CMake)
guest/               AOSP manifests, patch series, device tree, HALs
tools/nb.py          build / push / test driver
docs/specs/          contracts
```

---

## Status (2026-11-26)

| Card | State |
|---|---|
| F1, F2, F3, F5 | done, verified on the phone |
| F4 | workflow file written; never run (no GitHub remote yet) |
| S1, S2, S3, S5 | done, reports in `docs/spikes/` |
| S4 | done at the raised limit with the screen on; follow-up S4b open |
| S6 | not started |
| SP1, SP2, SP3, SP4, SP5, SP6, SP7, SP8 | written (SP7 as host-ipc.md, 2026-11-26) |

### M1 (2026-11-25)

Exit check met: `python tools/nb.py guest test m1` passes 55 of 55 inside the
app sandbox (target SDK 36, `untrusted_app` domain), Android 7.1 guest.

| Card | State |
|---|---|
| A1, L1, L2, L4, L5, H1, H2, H3, V1, V2, V3, V4, V6, V7, U1, U2, T1 | done |
| L3 | dropped: the loader edits the kernel's stack in place (SP1 section 6) |
| V5 (arm32 legacy syscalls) | written, compiles, **untested**: no 32-bit guest binary available until the own ROM or an API ≤ 24 armeabi image |
| C2 (metadata codec) | done early, with stat overlay and creation metadata from C3 |

Deviations from the card texts are recorded in the specs (SP1 and SP2 were
revised). Simplifications that remain are listed in SP2 section 12; the new
cards below come from that list.

### 2026-12-07: G15, G11, C7, B10, C9 and Android 13's EGL race

- **G15: rendering without the GPU for Android 8 and later.** The renderer
  runs on SwiftShader's OpenGL ES (the CPU) where the phone's GPU cannot
  run it, and for Android 8 and later with GPU rendering off; Android 7.1
  and older keep their own software renderer then. Nestbox's own Android 9
  ROM, GPU off, boots to the launcher and draws it; `guest uitest` 7/7.
  Google's Android 11, 12 and 13 images boot to the launcher on it too
  (Android 11 after a renderer fix to config matching). SwiftShader is fetched, patched and built by `nb.py build`; the APK grows
  by about 62 MB (renderer/README.md). New in the test driver: `guest boot
  --gpu --cpu-renderer`.
- **G11: screenshots in GPU mode** from the renderer (`VmService` action
  `SHOT`), on every version; `guest uitest` 7/7 in GPU mode (7.1).
- **C7:** `brk` works (an arena per process). **B10:** `O_NONBLOCK` on a
  binder descriptor. **C9:** `debuggerd` and tombstones on 7.1, 9, 13.
- **Android 13:** the ROM's boot properties now reach Android 12 and later
  (they went to `/default.prop`, which those versions do not read); the
  surfaceflinger crash in one boot of seven is gone, and the guest gets
  its screen density and navigation bar setting.
- `nb.py guest cprog <name> [--arm32]`: C test programs in
  `tools/guest/` (h4, c7, b10, tmpfile), built static and run in the guest.

### H4 (2026-12-07): guest pointer faults

- A bad pointer given to a call the shim handles now returns `EFAULT`, as
  from the kernel; before, the shim read it and the guest process died with
  SIGSEGV. Checked: path strings, xattr names, socket addresses, the
  `getsockname` length, `execve`'s argument array (syscalls.md section 11).
  Binder and ioctl structures are not checked yet.
- `nb.py guest cprog <name>` builds `tools/guest/<name>.c` as a static
  arm64 program and runs it inside the container (no boot needed);
  `tools/guest/h4.c` is the first, 15/15 on the F3.
- Cost: about 0.55 µs per checked page, against 3.5 µs for a whole trapped
  `faccessat` in the guest.

### E11 (2027-01-02): Android 15, the emulator's image

**Google's Android 15 emulator image** (`arm64-v8a-35_r02`, `rootfs fetch
35`, `guest setup --rootfs 35`, profile `35`) boots on the F3 in GPU mode to
Launcher3; `guest test m4` passes 31 of 31, and the screen, display, install,
audio and key suites pass. What it needed is in syscalls.md section 23 and, for
process groups, 21. The suites of the other eight versions pass with it.

- `sensortest` passes 13 of 14: the image's sensors HAL never turns the phone's
  sensors off (Android 11 to 15). Our own ROMs get `sensoroff.py`.
- **Our own ROM** (`nbox-15-arm64`, rom-build.md section 13), built and tested
  on the F3 the same day: a new phone made from it starts and stays up
  (`VmJobsTest`), `m4` 31 of 31, `sensortest` 15 of 15, and the install, audio,
  key, display and screen suites pass. nb-run's encoder patch for the image
  fits it too. In the app's list of ROMs and in the release from 0.7.7.
- The quick settings' Internet tile said "Networks unavailable" while the
  guest's network worked: it reads the details of a Wi-Fi network, which
  NestboxNet gives now (network.md section 6).
- System UI crashed while a video played in a browser: Android 15 lists no
  sound output on a phone without Bluetooth. The guest has an adapter now,
  which stays off (syscalls.md section 23); no new ROM is needed.
- **Apps** (`gametest.py`): 86 of today's apps and games, 64-bit ones from
  F-Droid and from a phone. 68 had no finding. None of the other 18 turned
  out to be Nestbox's fault: questions that wait for an answer, screens that
  do not move, 32-bit only apps, apps that want Google Play or microG. One
  test ended early once and passed twice after. F-Droid itself finds,
  downloads, installs and opens an app.

### E11 (2027-01-01): Android 14, the emulator's image

**Google's Android 14 emulator image** (`arm64-v8a-34_r04`, `rootfs fetch
34`, `guest setup --rootfs 34`, profile `34`) boots on the F3 in GPU mode to
Launcher3 in about 20 s the first time and 7 s after that, on a fresh
container and on a used one; `guest test m4` passes 29 of 29. What it needed
is in syscalls.md section 22.

- The image runs 64-bit programs only, as the ROMs of Android 11 to 13.
- Its graphics encoder is patched as 13's, at other addresses (nb-run's
  `PATCHES`); a ROM of our own needs its own entry.
- The image's SdkSetup turns USB debugging on at the first boot (syscalls.md
  section 22, `adbd`).
- **Our own ROM** (`nbox-14-arm64`, rom-build.md section 12), built and
  tested on the F3 the same day: a new phone made from it starts and stays up
  (`VmJobsTest`), `m4` 30 of 30, and the install, audio, key, display and
  screen suites pass. Of the emulator image's test apps, 13 of 14 run; the
  other one stops on Android 13 too. In the app's list of ROMs and in the
  release from 0.7.4.

### M7 in progress (2026-12-06): Android 13 (E11)

**Google's Android 13 emulator image** (`arm64-v8a-33_r02`, `rootfs fetch
33`, `guest setup --rootfs 33`, profile `33`, as 12's) boots on the F3 in
GPU mode to Launcher3 and the screen draws; 7 boots, all with one zygote
start, one of them with a surfaceflinger restart (below).
- apexd, not init, activates flattened APEX modules on 13, and skipped
  every module because `mkdir /apex/<name>` failed (the module is already
  unpacked there): such a `mkdir` now succeeds in the shim
  (syscalls.md 15.3).
- BPF: 13's users check each map's key and value sizes and abort on a
  mismatch (netd, gpuservice). nb-run reads the image's BPF objects and
  writes each map's `bpf_map_info` under `run/bpf` (`bpfmaps.rs`, 4 unit
  tests); the shim opens it for `BPF_OBJ_GET` and answers the info query
  from it. Array maps have all their indexes (zeros), as in the kernel.
  `socket(AF_KEY)` gets a stand-in (the stats map switch).
- netd exits on 13 when its firewall setup fails: `iptables-restore` and
  `ip6tables-restore` are a script that accepts every batch, answers
  netd's pings and lists empty chains (tether counters);
  `/proc/net/xt_quota` is a writable directory (data alerts; system_server
  died when the global alert failed).
- The renderer knows the render-control calls up to opcode 10067: 13's
  composer creates the primary display with `rcCreateDisplayById` and
  waited forever for an answer (renderer/README.md).
- The mapper patch has its own entry for 13's build (`PATCHES_33`).
- Regression on the F3 after these changes: 7.1 m4 17/17 (both modes),
  9 e9 31/31 (GPU), 4.4 e4 22/22 (both modes), 5.1 e5 20/20 (GPU); 11
  and 12 boot to Launcher3.
- Fixed 2026-12-07: in one boot of seven, surfaceflinger's first start
  loaded ANGLE and crashed. Android 12 and later read `/default.prop` only
  in recovery, so the ROM's `ro.` boot properties that the image's vendor
  `build.prop` does not set (`ro.hardware.egl`), and the screen properties
  (`qemu.sf.lcd_density`, `qemu.hw.mainkeys`), never arrived; the image's
  `on boot` action set `ro.hardware.egl`, racing surfaceflinger, which then
  found it unset and took the EGL loader's search without a suffix (EGL
  `emulation`, GLES `angle`). From API 31 the supervisor appends them to
  its copy of the vendor `build.prop` (`nb-run.rs`
  `write_vendor_build_prop`). 10 boots of 13 without a crash, each with
  the properties set.

### M7 in progress (2026-12-06): Android 12 (E11)

**Google's Android 12 emulator image** (`arm64-v8a-31_r03`, `rootfs fetch
31`, `guest setup --rootfs 31`, profile `31`) boots on the F3 in GPU mode
to Launcher3, the screen draws, three boots in a row with one zygote start
each and no crashes. Software mode does not work (as on 11: the image's EGL
needs the renderer).
- `rootfs fetch`: Android 12's compressed APEX modules (`.capex`) are
  unpacked from their `original_apex`. `/system/apex/<name>` keeps each
  module's `apex_manifest.pb`, so init lists the modules in
  `/apex/apex-info-list.xml` (its bind mount onto the unpacked module is a
  no-op); 12's linkerconfig makes ART's namespace visible only for modules
  listed as coming from `/system/apex` (zygote aborted: "no namespace
  called com_android_art").
- **Security fix, every version from 11 on:** the guest's adbd lives in
  its APEX module, `/apex/com.android.adbd/bin/adbd`, which nb-run did not
  hide: Android 11's guest adbd listened on TCP 5555 of every interface.
  Hidden now like `/system/bin/adbd`; checked on 11 and 12.
- bpfloader: the tethering module's programs are hidden too (12 loads them
  and reboots the guest when that fails).
- netd needs BPF on 12: the shim answers `bpf` itself (empty maps,
  syscalls.md 15.3), nb-run gives init's `cgroup.rc` a cgroup v2 root (`/`,
  where process groups already were), and a stand-in netlink socket may
  `connect` (netd's sock_diag listener).
- The pipe service `GLProcessPipe` answers a process id (12's GL library
  retried forever on end of file; surfaceflinger never registered).
- The renderer keeps half-float and 10-bit color buffers as RGBA8
  (surfaceflinger's wide-color buffers; gralloc failed and surfaceflinger
  and the composer crashed on null buffers).
- Binder security contexts (`BR_TRANSACTION_SEC_CTX`, binder-wire.md
  addendum E11): keystore2 refused every call without one and
  system_server aborted.
- No Bluetooth on 12: its real HAL (btlinux) needs an HCI device; the
  features are declared unavailable, so no Bluetooth stack starts.
- `ro.hardware.egl=emulation` as a boot property (profiles 30 and 31): the
  image sets it only in "on boot", after surfaceflinger started, which
  then sometimes loaded ANGLE and aborted. Existing Android 11 containers
  get it only when set up again.
- Regression on the F3: 7.1 m4 17/17 (both modes), 9 e9 31/31 (GPU),
  5.1 e5 20/20 (GPU), 4.4 e4 (both modes) pass; Android 11 boots to
  Launcher3 (GPU). The m4, e5 and e9 display checks now take the size
  from `wm size`: they expected 720x1280, and virtual phones made in the
  app have the phone's own size (1080x2400 on the F3).
- The mapper patch (`rcUpdateColorBufferDMA` becomes
  `rcUpdateColorBuffer`, as on 11) has its own entry for 12's build
  (nb-run `PATCHES_31`); the guest maps the patched copy.
- Android 13: see the entry above.

### M7 in progress (2026-12-01): Android 4.4 (E4 started)

**E4, Android 4.4 (Google's emulator image, `armeabi-v7a-19_r05`):**
boots to the Launcher and `BOOT_COMPLETED` in software and GPU mode
(`rootfs fetch 19`, `guest setup --rootfs 19`). The image is 32-bit only.
- Binder protocol 7 (closes B11's open part): `nb-binder/src/narrow.rs`
  widens 32-bit commands and narrows what goes back. The broker scans
  descriptors in the narrow layout; the shim answers `BINDER_VERSION` 7.
- `/dev/log/*` is emulated by the supervisor (`logger.rs`). Each boot's
  log is also `log/logcat.txt` in the container (the previous boot is
  `.1`).
- The phone refuses about a dozen old arm32 syscalls that 4.4's bionic
  uses, such as `ftruncate`, `accept`, `poll`, `sigsuspend` and `utimes`.
  The shim translates each to its modern call. `vfork` now runs as `fork`
  on every version: a vfork child shares the parent's memory, so the
  shim's work in it could change the parent's state.
- Dalvik gets heap sizes as boot properties: the emulator gave them
  through qemu-props.
- **One CPU (`uniprocessor` profile).** Google's 4.4 images are built
  non-SMP: no memory barriers in bionic, libcutils, libbinder or Dalvik.
  On several cores, Dalvik processes corrupted their heaps in most boots.
  Pinning the first process was not enough. The phone's kernel resets a
  task's affinity whenever Qualcomm's `core_ctl` parks a big core, and
  parked cores refuse pins (`EINVAL`). The supervisor now picks a CPU of
  the slowest cluster (never parked) that is also in the `background`
  cpuset (CPU 2 on the F3). A keeper thread (`cpupin.rs`) pins every
  guest thread to it again within 10 ms of a reset. Result: 8 of 8
  boots clean (5 software, 3 GPU), against crashes in almost every boot
  before.
- Log entries carry the writing process's pid (`SO_PASSCRED`), not the
  pid of the process that opened the device: zygote's children share
  its descriptor.
- With `--trace`, the shim writes faults (pc, lr, maps, a stack-scan
  backtrace) and unhandled syscalls to `log/kmsg.log`.
- `/dev/log/{main,events,radio,system}` exist as nodes (4.4's logcat
  checks them before opening). A reader takes in all pending writes
  first, so an entry is readable once its write returns.
- Suite `guest test e4 --boot 2 [--gpu]`: 19/19 in both modes. After
  the shim changes: 7.1 (own ROM: m2, m4, installtest, additionstest,
  m5), `e9` and `e5` pass, and no guest process is left.
- Later on 2026-12-01:
  - Commands joining the guest (`nb-run run`) get the variables the
    ROM's init scripts export (on every version): `pm` needs
    `BOOTCLASSPATH` on Dalvik. They are also pinned to the guest's CPU
    before they start: `pm` corrupted its heap before the keeper reached
    it.
  - The logger's ioctls are answered: `logcat -c` and `-g` work. A new
    reader gets the whole buffer: its socket was too small for a full
    one, so the newest entries were missing.
  - Nestbox's own `audio_policy.conf` for 4.4: the image's allowed
    recording at 8 or 16 kHz mono only.
  - testapps/hello now targets API 19 and up.
  - Phone (GPU mode): `installtest` 6/6, `audiotest` 11/11, and the
    screen is checked: the Launcher draws and a tap reaches it. `e4`
    19/19 in both modes; the 7.1, 9 and 5.1 suites pass.
  - Specs: binder-wire.md addendum E4, container-layout.md 2.6,
    syscalls.md 20.
- Nestbox's own 4.4 ROM `nbox4_arm` (rom-build.md section 10, profile
  `nbox-19`): an SMP build on every core, the framework's network as
  Ethernet, Nestbox's audio HAL. GPU mode: zygote's GL preload shared one
  renderer connection among all apps (fixed with
  `ro.zygote.disable_gl_preload`, also in Google's image's profile), and
  4.4's goldfish `readFully` over-read on short reads (patched). e4 22/22
  (20 of 20 GPU boots), installtest 6/6, audiotest 11/11.
  The 7.1 patches ported (2026-12-02): the fast path (96.8% of shim
  calls without a trap), su (additionstest 6/7 with `--su`) and the host
  clipboard (keytest 5/5). No TeleService, Bluetooth or WAPPushManager
  (own copies of the product chain; Settings' Status patched),
  additionstest 6/6. Package `nbox-4-4-arm` passes `rom test` (the
  importer now accepts 32-bit arm ROMs).
- Open: Google's 4.4 image still sees no network (container-layout.md
  2.6.1); the first boot after importing the own 4.4 ROM often has a
  ContactsProvider crash (an AOSP first-boot race).

### M7 in progress (2026-11-30): Android 5.1 (E5 done)

**E5, Android 5.1 (Google's emulator image, `arm64-v8a-22_r02`, 5.1.1,
64-bit only):** `nb.py rootfs fetch 22`, `guest setup --rootfs 22`
(profile `goldfish`, API 22). **It boots to Launcher2** in software and
GPU mode, with network, storage, sound and app installs:
`guest test e5 --boot 2` 20/20 (new suite `tools/guest/e5.sh`; 5.1's
toolbox has no sed, head, tail, printf or pidof), `installtest` 6/6,
`audiotest` 11/11. On the way:
- Init loads the SELinux policy itself (no second stage): the write to
  the fake `/sys/fs/selinux/load` blocked, a pipe being smaller than the
  policy. Now `/dev/null` (container-layout.md section 2.4).
- servicemanager refused every service: Android 5's libselinux denies a
  check of a class it cannot find. The fake selinuxfs defines 5.1's
  classes for ROMs below API 23 (section 2.4).
- NestboxNet needed `minSdk` 21. The framework then did not validate the
  network: Android 5 reads dnsproxyd's `getaddrinfo` answers in netd's
  pre-6.0 format (network.md section 3).
- No external storage: the image's SD card needs vold and a block device.
  The supervisor now answers vold's clients with a mounted card bound to
  `/data/media/0`, and `/data/.layout_version` keeps installd from moving
  `/data/media` on the first boot (container-layout.md section 2.5).
- Sound at 478 Hz instead of 440: the image's `/dev/eac` HAL plays at
  44.1 kHz. The supervisor now converts any output format to the
  player's 48 kHz stereo (audio.md section 3), which also helps Nestbox's
  HAL streams at other rates.
- Test fixes: installtest reads pm's two-line answer, audiotest no longer
  pipes into head or tail. `nb.py rootfs fetch` unpacked a new image over
  the previous one's files (one folder per image now).

Then (2026-11-30, second part):
- **Screen checked on the phone** (GPU mode): Launcher2 with its first-run
  hints, the app drawer opens on a tap, every app listed.
- **Signals:** a guest handler on its alternate stack that makes a trapped
  syscall needs a second signal frame there (SIGSYS). 5.1's bionic gives
  threads 8 KiB, less than two arm64 frames: the kernel killed the process
  with SIGSEGV, so the crash handler's re-raised SIGPIPE or SIGABRT became
  exit 139 (`ls -lR /system | true`). The shim now traps `sigaltstack` and
  replaces stacks under 64 KiB with its own (syscalls.md section 10), for
  every version: SIGPIPE exits 141, SIGABRT 134.
- Fresh 7.1 containers keep the shared folder's link on their first boot
  (installd writes `.layout_version` 3 without moving `/data/media`): not
  an issue.
- `ls -l /system/xbin` lists the hidden `su` but cannot `lstat` it, in
  every version: hiding binds it to a missing file, and directory listings
  are not filtered (that would trap every `getdents64`). Accepted.
- **Nestbox's own Android 5.1 ROM** (rom-build.md section 9):
  `nbox5_arm64-userdebug` from `android-5.1.1_r38`, package
  `nbox-5-1-arm64` (231 MiB, arm64 and arm32). `e5` 20/20 in GPU and
  software mode, `additionstest` 7/7, `installtest` 6/6, `audiotest` 13/13
  (Nestbox's HAL, test tone heard at 999 Hz), `rom test` passes (import,
  create, boot, delete through the app). `guest/build.sh` builds 5.x trees
  with Azul's OpenJDK 7 and two build-system patches
  (`guest/patches/build_core`). The 7.1 patches are in: libc fast path
  (97.5% of shim calls without a trap), `su` (`additionstest` 8/8 with
  `--su`), the host clipboard (`keytest` 5/5, after a settings overlay took
  the guest's lock screen away).
- Regression on the reference phone after the `sigaltstack` change: m4
  17/17, m2 13/13, installtest 6/6, additionstest 7/7, audiotest 11/11, m5
  10/10, VmJobsTest for three ROMs, e9 31/31, e5 20/20, no leftovers.

- Own ROM's screen checked on the phone (GPU mode): Launcher2 with
  Nestbox's hotseat (Browser, Gallery, all apps, Downloads, Settings);
  Settings opens from it and lists no Wi-Fi, Bluetooth or mobile network.

E5 is done.

After E5 (2026-11-30, the user's test with Angry Birds):
- No 32-bit app started on the 5.1 ROM: the 32-bit zygote refused every
  request ("App UIDs may not specify uid's or gid's"). It checks its
  peer's credentials, and the shim's `SO_PEERCRED` answer reads the
  peer's virtual uid from its state area with `process_vm_readv`, which a
  32-bit process cannot point above 4 GiB, where a 64-bit peer's zone is.
  It now reads a 64-bit peer through `/proc/<pid>/mem` (`pread64` takes a
  64-bit offset). Gallery and the game start; `e5` 20/20.
- Angry Birds runs in software and GPU mode, upright in landscape since
  display rotation (display-input.md section 11: the guest app
  NestboxDisplay reports and applies the guest's rotation, DisplayActivity
  turns with it). In GPU mode it was black: its window is
  RGB565, the renderer backed `GL_RGB` color buffers with 32-bit hardware
  buffers, and the GPU refused each frame's copy from the 16-bit surface
  (`glCopyTexSubImage2D`, `GL_INVALID_OPERATION`). `GL_RGB` buffers are
  RGB565 now (renderer/README.md); this was also the README's "GLES 1
  contexts stay black". Found by recording the GL streams and the
  `-PnbGlErrors` build. Cut the Rope was black for the same reason with
  another pair (an alpha-less 24-bit window, an RGBA buffer): the copy's
  intermediate buffer now takes each window surface's format.
- Cut the Rope's loading screen takes 53 s to the menu. Measured: not its
  ad requests (the new "Block ad servers" setting, network.md section 3.1,
  changes nothing for it), not the network, not a low frame rate (60 fps).
  Its GL thread does about 3 ms of work per frame, reading its assets in
  4-byte reads, and waits in `eglSwapBuffers` for the next frame. The
  renderer was using a whole core per thread for that loading screen:
  each frame's copy of a window into its color buffer bound the buffer's
  image to a new texture, which on Adreno maps and cache-cleans the whole
  buffer. Each guest context now keeps that texture: a quarter of a core.
  The load time did not change: the game paces it by its frames. No
  native comparison (the reference phone has a newer Cut the Rope
  installed, which an old version cannot replace).
- Four app problems found with the games, fixed (2026-11-30):
  - Libraries with text relocations (old games' native code) failed on
    the 7.1 and 9 ROMs: the phone refuses to make a patched file mapping
    executable. The shim now traps `mprotect` with `PROT_EXEC` and, on
    `EACCES`, puts an anonymous copy in the range's place (syscalls.md
    section 12; it was designed as card C8's execmod fallback). Angry
    Birds runs on the 7.1 ROM.
  - Network interfaces: the sandbox hides them, so Java's
    `NetworkInterface` threw. The guest now sees `lo` and `eth0` through
    route netlink (a supervisor service), the interface `ioctl`s and
    files in `/sys/class/net` (network.md section 10).
  - The network is Wi-Fi to apps, not Ethernet (network.md section 6), and
    the app's NestboxNet replaces the copy in Nestbox's own ROMs.
  - The display reconnects when its guest restarts under it
    (display-input.md section 11).
- On the 7.1 ROM it fails earlier: its library has text relocations, and
  the phone refuses to make the code writable ("can't protect segments").

### M7 (2026-11-28): Android 9 (B11 and E9 done, 2026-11-29)

**Nestbox's own Android 9 ROM (2026-11-29, rom-build.md section 8):**
`nbox9_arm64-userdebug`, built on a new pod from `android-9.0.0_r61`.
- It has Nestbox's additions: the network agent, no telephony, Bluetooth
  or NFC, Nestbox's audio HAL, the boot animation, the home screen, the
  libc fast path (99.1% of shim calls without a trap) and `su`.
- It passes:

  | Suite | Result |
  |---|---|
  | `e9` | 27/27 |
  | `m5` | 10/10 |
  | `additionstest` | 7/7 |
  | `installtest` | 6/6 |
  | `audiotest` | 11/11 |

- The signed package `nbox-9-arm64` imports and boots through the app
  (`rom test`).
- Runtime fix found on the way: a 32-bit process could not pass three or
  more descriptors over binder. The shim rounded `sendmsg`'s control
  length to its 12-byte header, and the 32-bit compat path reads the
  padding as an empty header (EINVAL). That broke the 32-bit audio HAL's
  stream queues.
- `--trace-binder` now also names where an object is refused (a source
  line) and which descriptors a write needs.
- Not looked at on the screen: the phone was locked.
- Android 7.1 after the descriptor fix: `m4` 17/17, `m2` 13/13,
  `installtest` 6/6, `additionstest` 7/7, `audiotest` 11/11, `m5` 10/10
  on Google's image, `VmJobsTest` for both ROMs, and no guest process left.
  Host: 68 tests, clippy and fmt clean.

**B11, the binder side:** done for the contexts and the Android 8
commands. Spec: binder-wire.md, addendum B11. Protocol 7 is still open and
is needed for E4.
- `/dev/hwbinder` and `/dev/vndbinder` are separate drivers in the broker,
  with the `hwbinder` profile.
- New commands and objects: `BC_TRANSACTION_SG`, `BC_REPLY_SG`,
  `BINDER_TYPE_PTR` (with parent fix-ups), `BINDER_TYPE_FDA` (closed on
  free, as Linux 4.14 does) and `BINDER_SET_CONTEXT_MGR_EXT`.
- The binder descriptor is now a socket (one inode per context), and the
  receive buffer is always mapped shared: a private mapping showed stale
  data.
- Tests: 2 new `nb-binder` tests, 64 on the host in all.

**E9, Android 9 (Google's emulator image, `arm64-v8a-28_r02`):** started.
`nb.py rootfs fetch 28` cuts the system and vendor partitions out of the
GPT images, and `guest setup --rootfs 28` gives `main` the profile
`goldfish, hwbinder`. **Android 9 boots to the end** in GPU mode on a
fresh container: `sys.boot_completed=1` with Launcher3 in front, and no
process crashes. On the way there:
- init's second stage runs, `hwservicemanager` starts (B11's "done when"),
  and the HALs register;
- zygote, system_server and SystemUI start;
- two last fixes, both later on 2026-11-28:
  - The driver sends a deferred `BR_TRANSACTION_COMPLETE` before a
    `BR_DEAD_REPLY` or `BR_FAILED_REPLY`, as Linux 4.14 does. Sent after it,
    the completion reached a libhwbinder thread back in its loop, which
    aborted system_server ("getAndExecuteCommand returned unexpected
    error"). New test: `a_dead_reply_comes_after_the_deferred_complete`.
  - Codec2 is off for this image (`debug.stagefright.ccodec=0`; the image
    prefers it at 4). It needs `/dev/ion`, and its users (system_server,
    SystemUI) crashed. A ROM's boot properties other than `ro.` now go
    into a copy of `/vendor/build.prop`, the last property file init
    loads, so that they override the image's. `ro.` properties stay in
    `default.prop`.

Fixed on the way. Each item is a change to the runtime, kept for Android 7.1
too:
- init: `/sys/fs/selinux/null`, `INIT_STARTED_AT` / `INIT_SELINUX_TOOK`,
  `kptr_restrict`, and the vendor fstab.
- The phone's device tree is hidden from the guest (Android 9's init turned
  it into `ro.boot` properties).
- `/system/bin/adbd` is hidden too. Android 9's adbd lives there, and it
  was running; no TCP port was open.
- Capability calls are emulated: `PR_SET_SECUREBITS` and `PR_CAP_AMBIENT`.
- Raising a resource limit beyond the sandbox's is reported as done.
- lmkd gets the old in-kernel interface as plain files.
- The emulator's sensors service answers "no sensors". Its silence aborted
  the sensors HAL, and with it system_server.
- netd's netfilter-log configuration counts as sent.
- Abstract unix sockets have the guest's own namespace (paths.md section 8,
  with the `@xtables` exception).
- Debug: `guest boot --gpu --trace-binder` now traces too, and there are
  `tools/guest/logdump.sh`, `pull_log.py`, `binder_maps.sh` and
  `netdstack.sh`.

**On the screen (2026-11-29):** the home screen showed Android's "There's an
internal problem with your device" dialog: the vendor-interface check
failed on the phone's 4.19 kernel, which Android 9's matrix does not list.
A Treble image is now shown the kernel its matrix asks for, a `uname`
release and a matching `/proc/config.gz` (container-layout.md section 2.2).
After that the home screen is clean, and a touch on Gallery opens it.
The binding slots went from 32 to 48, since Android 9 uses nearly all of the
old 32, and running out is now an error rather than a crash.

**Tests (2026-11-29):**
- New suite `tools/guest/e9.sh`, run as
  `nb.py guest test e9 --boot 2 --gpu` after `guest setup --rootfs 28`.
  `guest test` takes `--gpu` now. It checks boot, the launcher, the
  binder contexts and HALs, INetd, the kernel identity, the profile's
  properties, storage, the screen and touch, and that nothing crashed.
  It passes 23/23 on a fresh container.
- The network suite also passes on Android 9:
  `guest test m5 --boot 40 --gpu` 10/10 (DNS, TCP, HTTP, the framework
  validates the network, no netd errors).

- Screen check of the own ROM on the phone (2026-11-29): it renders like
  Google's image. Fixed after it: the hotseat's empty slot, the camera
  provider's restart loop (rom-build.md section 8), the DHCP client loop
  on both images, and the battery: the guest now has the phone's
  (container-layout.md section 2.3; on mains power, so its screen stays
  on). `e9` has 31 checks; own ROM and Google's image pass.

Open for E9:
- A first boot of a fresh container crashed system_server twice in 2 of
  10 runs of `guest test e9 --boot 2 --gpu` (2026-11-29; not seen in the
  19 fresh boots after it, 16 of them that test): `InputMethodManagerService$Lifecycle` threw in its
  constructor (cause not captured), then StorageManagerService found no
  vold (`IVold.fstrim` on null), and apps could not open their databases
  (`SQLITE_CANTOPEN`). No guest processes were left over from the run
  before. Both failures came under load: the first boot right after
  pushing a 1.1 GB rootfs to the phone, the other the second of two
  back-to-back runs. A guess to check when it returns: the phone's low
  memory killer ending guest processes (vold) during the first boot's
  compilation. `e9.sh` now prints the crash buffer's exceptions and causes
  when its crash check fails, and saves the whole log to
  `<container>/root/data/nb-e9-log.txt` (and `nb-e9-crash.txt`).
- ART's boot image: after an unfinished boot, `patchoat --verify` fails and
  the dalvik cache is pruned, and then system_server cannot load
  `services.jar` (its code is only in the shipped odex). Fresh containers
  are not affected. Not reproduced on 2026-11-29: a boot stopped after 3, 8
  or 20 s, followed by a full one, completes. It was seen while zygote and
  system_server were still crash-looping. The probable cause is ART's
  count of unfinished zygote starts, which prunes the cache after repeated
  failures. Another candidate: guest processes that outlived their guest
  (the logd leak below), still running beside the next boot. Left open until
  it is seen again.
- Software rendering: Android 9 needs GPU mode. The app always boots in
  GPU mode; only `nb.py guest boot` without `--gpu` uses software mode.
  Tried on 2026-11-29, then reverted:
  - Without the GPU, EGL picks SwiftShader (`qemu.gles=2`), which the arm64
    image lacks.
  - With `/vendor/lib64/egl` hidden, EGL falls back to `libGLES_android`
    (`qemu.gles=0`). It loads it from `/vendor/lib64/egl` in the SP-HAL
    namespace, which works with a copy and the linker's configuration
    extended.
  - SurfaceFlinger then stops: "requires OpenGL ES 2.0 minimum", and
    `libGLES_android` is ES 1.
  - Software mode for Android 9 therefore needs a GLES 2 software
    renderer: SwiftShader in Nestbox's own Android 9 ROM (built on the pod),
    or one on the host side.

**Sound and the rest (2026-11-29, later):**
- Audio works on Android 9. The image's HALs are in `/vendor/lib64/hw`,
  where the substitution of the `/dev/eac` HAL (`goldfish_legacy`) for the
  ALSA one now happens too. `audiotest` passes 11/11 on Android 9: the tone
  is heard on the phone at 440 Hz, and recording gets silence on time.
  `audiotest` now sets media to full volume for its tone and puts it back.
  The default was 11 of 15 on 7.1 but is 5 of 15 on 9, which left the tone
  too quiet for the level check.
- Init's `PATH` follows the version (`profile::Boot.path`). Android 8 and
  later put the vendor's directories last. With 7.1's order, a plain `sh`
  was `/vendor/bin/sh`, which replaces `PATH` with the vendor's directories,
  so `pm` and `am` (scripts that run `cmd`) failed: "cmd: not found". With
  that fixed, `installtest` passes 6/6 on Android 9.
- The tests read the activity in front from `mFocusedActivity`, which
  Android 9 dropped. They now fall back to `mResumedActivity` (`FOCUSED_SH`
  in nb.py).
- Guest processes left behind: Android 9's logd makes itself non-dumpable
  (`PR_SET_DUMPABLE`). The supervisor then cannot read its state area, so it
  never found and killed it. One logd per Android 9 boot was still running
  (7 of them). The shim now accepts `PR_SET_DUMPABLE` without acting on it.
  After a stop, no guest process is left.
- `guest test` runs its suite through the test runner's service, as
  `guest script` does. Through the activity, a suite sometimes never
  started (with `--boot --gpu`, 2 of 3 runs).
- `e9.sh` has 4 more checks: the shell's `PATH`, `pm`, the HAL, and the
  mixer's output. It passes 27/27 on a fresh container.

**Through the app (2026-11-29):**
- `nb.py rom pack --api 28` makes `aosp-9-dev` ("Android 9 (emulator image,
  development)"). The manifest carries the version's profile from
  `GUEST_PROFILES`, as `guest setup` does; 7.1's manifest is unchanged.
- `nb.py rom test build/roms/aosp-9-dev.nbrom` passes. `RomImportTest`
  imports the signed package. `VmJobsTest` creates a phone from it,
  boots it through VmService to running, and deletes it.
- `rom test` no longer passes an empty `rom_version` (a development image
  has none), which had broken `am instrument`'s command line.
- This is for this phone only: the image is under the Android SDK licence.

Android 7.1 after all of this (rerun 2026-11-29 after the sound, `PATH` and
`PR_SET_DUMPABLE` changes): `m2` 13/13, `m4` 17/17, `installtest` 6/6,
`additionstest` 7/7, `audiotest` 11/11, `m5` 10/10 on Google's image, and
`VmJobsTest` for both ROMs. No guest process was left after the run.
`keytest` was not run. Host: 68 tests.

### M7 in progress (2026-11-28): per-version profiles (E0)

Spec: `docs/specs/container-layout.md` section 2.1. **E0 done.** The boot
now takes what is version- and hardware-specific from the ROM's manifest
(`nb_supervisor::profile`): the profile bits, the kernel command line from
`boot_props`, other boot properties into `default.prop`, and the
environment. Before, `nb-run` always used the Android 7.1 emulator values
and ignored the manifest.

- **Container copy:** each phone keeps a copy of its ROM's `rom.json`
  (`nb-run extract --rom`, passed by the app). Phones without one (`main`,
  and phones made before E0) get the built-in 7.1 profile.
- **`goldfish` only:** the emulator's pipe device, `/dev/eac`, its HAL
  substitutes and `qemu.gles` now depend on the `goldfish` profile. The
  fstab names come from `ro.hardware`.
- **Import:** ROMs with profiles this runtime does not implement yet
  (`hwbinder`, the legacy devices, `anon-copy`), with unknown ones, or with
  boot properties Nestbox sets itself, are refused, before their payload is
  read.

Tests: 8 new unit tests (62 on the host in all). `VmJobsTest` passes for
both installed ROMs. `main` boots with the same command line as before;
`m4` 17/17 and `additionstest` 7/7.

The pod was terminated on 2026-11-28. E9 starts on Google's Android 9
emulator image; a new pod is needed only for Nestbox's own Android 9 ROM.

### M6 in progress (2026-11-28): release pipeline (R8), 0.1.0 published

Spec: `docs/specs/release.md`. **R8 done.** The repository is public at
`github.com/BrainCluster/nestbox`, and **Nestbox 0.1.0** is released
(`v0.1.0` at `debc801`). The release holds the signed APK, the ROM build
2026.11.27.2206, its manifest and `SHA256SUMS`. The Release workflow rebuilt
the APK from the tag after publishing and confirmed that the published APK
is that build plus a signature.

The first CI run on `main` failed because `gradlew` and the other scripts had
no executable bit, having been committed from Windows. They are fixed; CI and
Release now pass. The signing keys are backed up off the PC. The GitHub CLI is
at `~/.nestbox/tools/gh/bin`, and `nb.py release` needs it on `PATH`.

What R8 consists of:
- **Pipeline:** `nb.py release tag | build | finish | verify` and `.github/workflows/release.yml`. A pushed tag builds the unsigned APK on CI, in a draft release. `release finish --publish` signs it on the PC with the new APK release key (`~/.nestbox/apk-release.p12`, fingerprint in `keys/apk-signing.sha256`), checks that it is CI's build plus a signature, adds the signed ROM, its manifest, `SHA256SUMS` and notes, and publishes. Publishing rebuilds the APK on CI and compares it.
- **Reproducible APK:**
  - Rust and the renderer no longer write machine paths into the binaries.
  - AGP's encrypted dependency list is left out.
  - NestboxNet has a fixed, published key.
  - The tools are pinned.
  - Two checkouts at different paths now build the same APK.
  - Windows builds differ from Linux ones only in Rust's path separators, so releases come from CI.
  - A draft of the F-Droid metadata is in release.md section 5.1.
- **App:** **Download ROM...** starts with the latest release's ROM. A new **Check for updates** button asks GitHub only when the user presses it (`Updates.kt`; `UpdatesTest` 3/3, `HomeScreenTest` 10/10, `UpdatesCheckTest` against GitHub). The version is now 0.1.0 (code 100).
- **ROM updates:** the importer lets a later signed build of an installed ROM replace it. `rom test` passes with R7's ROM over R3's. ROM build versions now include the time.
- **CI fixes:** the first clippy run with the pinned compiler found two errors in `devipc.rs`; both are fixed, and `fbdev.rs` is formatted as rustfmt wants, so `ci.yml` can pass.

Not yet run: the release APK on the test phone. The phone has the debug build, which has a different signature, so installing the release would mean uninstalling the app.

### M6 in progress (2026-11-27): guest additions (R7)

Spec: `docs/specs/rom-build.md` section 7. **R7 done**: the ROM has the
host clipboard link (Android 8.0's `HostClipboardMonitor` patched into
`ClipboardService`; `guest keytest` 5/5), NestboxNet built in (the app no
longer copies it into this ROM), no telephony, Bluetooth or NFC (and a
hardware feature list without what Nestbox lacks), Nestbox's default home
screen icons, a boot animation drawn at build time, and `su` for apps
behind a new per-phone **Root access for apps** setting (off: hidden).
For that the shim now applies set-user-ID and set-group-ID on exec. Cold
boot through the app, new `nb.py guest boottime`: 8.5 s (target: under
25 s), 6.3 and 10.6 s for two new containers' first boots. New `guest additionstest`
7/7 (8/8 with `guest boot --su`); `m4` 17/17, `m5` 10/10, `uitest` (now
finds the Display row itself: the list moved), `displaytest`,
`installtest`, `audiotest` pass; the SDK image still passes `installtest`,
`keytest`, `m5`. Fixed on the way: a command joining a running guest
(`nb.py`'s guest shell) rewrote the guest's kernel command line from its
own flags, so `/proc/cmdline` lost `qemu.gles=1` in GPU mode; nb-run now
writes it at boot only.

### M6 in progress (2026-11-27): audio HAL (R6)

Spec: `docs/specs/audio.md` sections 2.2 to 4. **R6 done for everything a
test can reach**: Nestbox's ROM has its own HAL, `audio.primary.nbox`
(`guest/device/nbox_arm64/audio`), with one `/dev/nbpcm` connection per
stream that says its direction and format, so the supervisor knows when
the guest records. The app's new `AudioIn` records from the phone's
microphone on the supervisor's new `run/mic` socket, in the guest's format
(8 to 48 kHz, mono or stereo), behind a per-phone **Use the microphone**
setting (off by default; Android's permission dialog) and a foreground
service of type `microphone`. `guest audiotest` gained recording checks
and `guest boot --mic-tone HZ` a debug test tone in place of the
microphone: 13/13 on the ROM (the guest hears 1000 Hz at 999 Hz, 48 kHz
mono and 16 kHz stereo, in real time), 11/11 without the tone, 9/9 in
software mode, 11/11 on the SDK image. Found on the way: the SDK images'
`/dev/eac` queued seconds of silence while nobody recorded, so a recording
ran faster than real time; the supervisor's send buffer there is now
minimal. Not yet done: a recording from the real microphone, by hand
(needs the user to allow it). `m4` 17/17, `uitest`, `displaytest`,
`installtest` pass on the ROM; `keytest` still 3/5 (R7).

Seen once, not explained: on the SDK image, after a stop, rebuild,
reinstall and boot, the image's `/system/framework/oat/arm64` was empty
and system_server could not start (`ClassNotFoundException:
com.android.server.SystemServer`). Not reproduced in three tries of the
same steps; `guest setup` again fixed it.

### M6 in progress (2026-11-27): binder (R5)

Spec: `docs/specs/rom-build.md` sections 6.1 and 6.2. **R5 done**, redefined
by its benchmark (`tools/guest/binderbench.sh`): R4 already sends binder's
ioctls through the entry table, so no libbinder shortcut. Instead: 32-bit
binder leaked every receive buffer (the shim sign-extended a map address
above 2 GiB) and slowed down the longer it ran, now fixed (6.5x on a
20,000-call run, and no more buffer exhaustion in long-running 32-bit
services); `BR_TRANSACTION_COMPLETE` of a synchronous call is deferred as
in Linux 4.14, 3 requests per call instead of 4: +18 to 24% (64-bit), +22%
(32-bit). Broker profiling: its time is `sendmsg` waking guest threads
(22 us of the ~35 per request); spinning, priority and reordering did not
help (6.2). All suites pass on the own ROM and the SDK image.

### M6 in progress (2026-11-27): libc fast path (R4)

Spec: `docs/specs/rom-build.md` section 6. **R4 done**: the shim maps the
entry table and a container-wide statistics page (`nb.py guest stats`);
`guest/patches/bionic` makes 49/51 libc syscall wrappers (arm64/arm: every
always-trapped call plus `ioctl` and `mmap`) call the table instead of
trapping, found with `mincore` so the ROM still runs without Nestbox; they
are in libc, the linker and static `init`. Traps in a 120 s boot: 143,465
to 152,829 before, 1,862 to 2,115 after (98.7% fewer; the rest is
process control). Boot time unchanged within noise, `ls -lR` 3% faster:
traps cost a few microseconds here. All suites pass (keytest's clipboard
still R7), in software and GPU mode, and on the SDK image. Found on the
way: the ROM's audio HAL played at 44100 Hz (a 440 Hz tone at 478 Hz in
GPU mode); now patched to 48000 with an `audio_policy.conf`. `nb.py rootfs
import` takes `build.sh package`'s `rootfs.tar.zst`.

### M6 in progress (2026-11-27): own ROM package (R3)

Spec: `docs/specs/rom-build.md` section 5. **R3 done**: `guest/build.sh
package` turns the build into `rootfs.tar.zst` + `rootfs.json` on the build
machine without mounting (`guest/mkrootfs.py`: owners and modes from AOSP's
`fs_config`; `/system` matches the loop-mounted `system.img`; sorted,
fixed times). `nb.py rom pack --from-build` signs it on the PC as
`nbox-7-1-arm64.nbrom` (316 MiB; manifest with ABIs arm64-v8a,
armeabi-v7a, armeabi and a `build` block). `nb.py rom test` (new
instrumented `RomImportTest`, then `VmJobsTest` with that ROM): the app
imported it, verified, in 3.1 s, and a virtual phone made from it booted
to `sys.boot_completed`. File capabilities are not stored (Nestbox does
not read them). ROM ids allow no dots; `rom pack` now checks.

### M6 in progress (2026-11-27): own ROM boots (R2)

Spec: `docs/specs/rom-build.md` section 4. **R2 done**: `nbox_arm64-userdebug`
(`guest/device/nbox_arm64`: the emulator device without sensors HAL, qemud,
qemu-props, recovery or mounts; Launcher3; hardware name still `ranchu`)
builds in 17 min and boots in a fresh container to the launcher
(surfaceflinger: boot finished after 3.5 s). `guest test m4` 17/17,
`uitest` 7/7, `installtest` 6/6, `audiotest` 3/3, `displaytest` 7/7 on it;
`keytest` 3/5 because AOSP 7.1.2's framework has no emulator clipboard link
(added to R7). It is the first guest with 32-bit programs, which needed
shim fixes (syscalls.md section 18: mmap addresses above 2 GiB, the old
`sigaction`, `ftruncate64` under the phone's app filter, loader choice in
`nb-run`); system_server also needed a `/d/wakeup_sources`. nb-run skips
an image substitute the image does not have. `nb.py rootfs import DIR`
turns the build's images into a rootfs tar; `guest setup --rootfs nbox-25`.
The SDK image still passes all six suites.

### M6 in progress (2026-11-26): build machine (R1)

Spec: `docs/specs/rom-build.md`. **R1 done** (without Docker: the build
machine is a rented RunPod CPU pod, itself a container, so `guest/build.sh
setup` prepares any Ubuntu 18.04 system instead of a Dockerfile). Stock
`aosp_arm64-eng` of `android-7.1.2_r39` builds: 49,485 steps in 21 min on
32 vCPUs, `system.img` 1.8 GB (fingerprint
`Android/aosp_arm64/generic_arm64:7.1.2/N2G47J/...`). Shallow checkout
without Mac prebuilts 30 GB, `out/` 56 GB, ccache 13 GB. The source server
rate-limits 32 parallel fetches (HTTP 429); sync uses 8 with retries.

### M5 in progress (2026-11-26): screen per virtual phone (K8)

Spec: `docs/specs/display-input.md` section 10. **K8 done** (and with it
G8): the screen is chosen when a virtual phone is created and can be
changed in its settings; it is `display` in `container.json`. The list
starts with the phone's own screen (here 1080 × 2400 at 396 dpi), marked
recommended and preselected when the guest's limits allow it, then 720 ×
1280 at 320 dpi, 1080 × 1920 at 420, 1080 × 2340 at 440 and 1440 × 2560 at
560. The
app passes it as `nb-run run --display WxH@DPI`; the framebuffer, the
shim's framebuffer ioctls and touch axes (`ProcState.display`) and the
renderer's size follow it, and the density reaches the guest as
`qemu.sf.lcd_density` in a copy of its `/default.prop`. Exit check: `nb.py
guest displaytest` passes at 1080 × 1920 / 420 dpi in software mode (7/7)
and through the app's service with the GPU (6/6, no framebuffer check in
that mode); a tap on the phone's own screen in the app's display opened
the guest's Display settings; at the phone's own 1080 × 2400 / 396 dpi
`displaytest` passes 7/7 too. The display now uses the whole screen
(under the camera cutout too) and the guest draws its own navigation bar
(`qemu.hw.mainkeys=0`) instead of the app's button strip, so a guest at
the phone's resolution fills the screen; its Back and Home, tapped on the
phone's screen, work. At the default size `displaytest`,
`uitest` and `guest test m4` still pass.

### M5 in progress (2026-11-26): settings, logs, licences (K7)

Spec: `docs/specs/settings-logs.md`. **K7 done**: each virtual phone has
settings (name, GPU rendering, clipboard sharing; in `container.json`)
and "Export logs…", which saves a zip with `info.txt`, the container's
`log/` files, the guest's logcat and the app's own log. `LogExportTest`
(exit check) boots `main` and finds the supervisor log, the guest kernel
log and the guest logcat in the zip. The licences screen lists 110
components with their texts, generated by `nb.py licences`.

### M5 in progress (2026-11-26): phone check (K6)

Spec: `docs/specs/onboarding.md`. **K6 done**: the phone check
(`ChecksActivity`) opens on the app's first start and from the home
screen. It checks ABI, page size, free space, the phantom-process limit
and the battery-optimisation exemption; the home screen names the first
problem. The limit is lifted through root or Shizuku when the user taps
the button, else the screen shows the adb commands. `DeviceChecksTest`
(rules) and `ChecksScreenTest` (each check passing and failing, with its
fix) pass; `DeviceProbeTest` reads the real phone. On this phone (Android
17) the app reads the limit without root. **Not tried on a phone:** the
root and Shizuku buttons themselves (they need the user to grant root or
Shizuku's permission), and a phone whose limit is low.

### M5 in progress (2026-11-26): VM list and ROM manager (K4, K5)

Specs: `docs/specs/container-layout.md` section 3 (package format changed
to one `.nbrom` file), `docs/specs/host-ipc.md` section 4.1 (jobs).

**K5 done**: ROMs import from a file or an https download, with signature
(minisign, the project key in `keys/rom-signing.pub`; the secret key lives
outside the repository) and checksum checks. Unsigned ROMs import only
after the user confirms and are labelled unverified. `rompkg.rs` has unit
tests for valid, unsigned, tampered, wrongly signed, corrupt, cut-off and
unsupported packages. On the phone a signed 251 MiB package imported in
about 5 s, and a changed byte was caught. `nb.py rom pack` makes packages
from the development image.

**K4 done** except display choices: the home screen lists virtual phones
(state, ROM, size) with start, open, stop, delete, and creates new ones
from an installed ROM. A new one is ready in about 5 s. Deleting never
follows symlinks (`rmtree.rs`), so the phone's shared folder survives
(`VmJobsTest`). `HomeScreenTest` drives the screen against fake data.
Resolution, DPI and RAM could not be chosen then: the runtime fixed 720 ×
1280 at 320 dpi (card K8, since done; RAM still cannot be chosen).

Imports, creation and deletion run in the `:vm` process as foreground jobs.
A job started from a screen would otherwise be frozen by Android as soon as
the user switched away (seen: an extraction stopped dead in
`do_freezer_trap`).

### M5 in progress (2026-11-26): app processes and display (K1, K2, K3)

Spec: `docs/specs/host-ipc.md` (SP7, written for this).

**K1 done**: `IVmService` / `IVmCallback` / `VmStatus` AIDL and the
Kotlin wrapper `VmClient`. `IpcRoundTripTest` calls every method on a fake
service in another process. **K2 done**: `VmService` runs in its own `:vm`
process with the state machine Stopped → Starting → Running → Stopping
(`VmStateMachine`, unit-tested), a notification with a Stop action, and
"Running" meaning the guest's `sys.boot_completed`. `VmServiceTest` starts
and stops the real guest (about 10 s to Running). The supervisor stays a
child process instead of the planned `nb-host` JNI library (host-ipc.md
section 1), and it now stops the guest when `:vm` dies. **K3 done** for
portrait: full screen, the guest's buttons in the strip beside its screen,
and the GPU surface handed to `:vm` through the AIDL. Landscape layout is
written but not yet seen on the phone. A guest app turning its own screen
sideways is not followed yet.

`python tools/nb.py instrument` runs these tests. Gradle's
`connectedAndroidTest` must not be used: it uninstalls the app afterwards,
which deletes every container.

### M5 in progress (2026-11-26): keyboard and clipboard

Spec: `docs/specs/clipboard-keyboard.md`.

**X3 done**: `python tools/nb.py guest keytest` passes. Text can be typed
into a guest text field from a keyboard (the guest's input device is now
also a full PC keyboard) and pasted from the host. The clipboard is shared
both ways through the guest's own emulator clipboard service:
guest copies become the phone's clipboard, and the phone's clipboard
reaches the guest whenever the guest's screen has the focus. The phone's
on-screen keyboard is not used; the guest's own keyboard works for touch
typing.

### M5 in progress (2026-11-26): audio

Spec: `docs/specs/audio.md`.

**X1 done** for output: the guest's sound plays on the phone.
`python tools/nb.py guest audiotest` passes in both modes; with the app's
player connected a 440 Hz tone from a guest app arrives at 440 Hz. The
guest uses the image's legacy emulator HAL on an emulated `/dev/eac`; the
supervisor paces the guest's mixer in real time even with no player, so
idle CPU stays at 1%. Microphone: silence.

### M5 in progress (2026-11-26): APK install and shared folder

Spec: `docs/specs/apps-and-files.md`.

**X2 done** for the automated path: `python tools/nb.py guest installtest`
passes 6 of 6. An APK opened with Nestbox ("Open with" or "Share" from a
file manager) installs into the running guest, appears in the guest's app
list and starts. `/sdcard/Shared` in the guest is the phone's
`Android/data/org.nestbox.app/files/Shared`, both ways. The main screen
also has an **Install app…** button using the phone's file picker; that
one was not tried by hand yet.

### M5 in progress (2026-11-26): network

Spec: `docs/specs/network.md`.

| Card | State |
|---|---|
| W1 (dnsproxyd) | done in the supervisor, with `fwmarkd`; the shim sends guest connects to those sockets there. Wire formats unit-tested |
| W2 (netd) | done as a stub in the supervisor; system_server's commands all succeed. It must wait for the guest `netd`'s binder service, see the spec |
| W3 (connectivity presence) | done: NestboxNet, a privileged guest app, registers an Ethernet network; the guest has a default network |

Verified end to end: `python tools/nb.py guest test m5 --boot 2` passes
10 of 10 (names resolve through dnsproxyd, TCP and HTTP by name, the
framework's network is the default and passes Android's own internet
check). The guest's WebView browser loads https://example.org. Requires the
app's network access to be allowed on the phone (LineageOS has a per-app
switch; it was off for Nestbox).

Also fixed on the way: the debug `TestRunnerService` stopped its
foreground state when any one run ended, leaving a booted guest in a
cached app without network access.

### G10 and G13 (2026-11-26)

**G13 done.** Every packaged library is linked with 16 KB page alignment:
`runtime/.cargo/config.toml` for the Rust programs (the 32-bit ones were
at 4 KB), `renderer/CMakeLists.txt` for the renderer. Checked with
`llvm-readelf -l` on all 18 libraries in the APK; the compatibility
dialog no longer appears.

**G10 done.** Measurements on the reference phone, while the guest's
Settings list is dragged for 3 s (`display-input.md` section 7):

| | Software | GPU |
|---|---|---|
| Guest frames per second | 60 | 60 |
| CPU of guest and app together | 140% of a core | 72% |
| Idle CPU | 1% | 2% |

The largest gain was not in graphics: the guest's `system_server` used a
whole core at all times, in both modes, because the emulator GPS library's
state thread spins when its pipe service answers with end of file. The
supervisor now holds `qemud:gps` open (syscalls.md section 15.2).

Frames are counted the same way in both modes now: the renderer
increments the framebuffer trailer's counter on every posted frame, so
`nb.py guest fps` and the UI test's scroll check work in GPU mode.

Not done, deliberately: the renderer's single decode lock stays. It costs
nothing measurable at this load (the renderer uses 28% of a core at 60
fps), and removing it needs a helper EGL context per thread (card G14).
No host vsync either: the guest paces itself at 60 Hz, which matches the
display.

Also fixed: `VmService` now goes to the foreground before handling a stop
request. A stop sent with `startForegroundService` used to get the whole
app process killed five seconds later.

**G14 — Parallel decoding** `[M]` — Give each render thread its own helper context (`FrameBuffer::bind_locked` keeps the previous context in members, not per thread) and drop the global decode lock. *Done when:* two GL apps drawing at once each keep their frame rate.

### G7: GPU rendering (2026-11-26)

The guest now renders through the phone's GPU by default when started from
the app. The emulator's host renderer ("emugl", 2016 release) was ported to
Android as `renderer/` (`renderer/README.md` has provenance and every
change). The guest's own GL libraries, already in the image, send their
calls over the emulator pipe; the supervisor hands each such connection to
the renderer in the app.

Checked on the reference phone: the launcher, Settings and the status bar
are drawn by the GPU at the surface's native resolution; the guest reports
`GLES: Qualcomm, Adreno (TM) 650, OpenGL ES 2.0`; **the guest's Gallery
starts** (it crashed in software mode for lack of an ES 2 config).

| Card | State |
|---|---|
| S6 (renderer choice) | decided without a separate report: legacy emugl, because it is self-contained and matches the Android 7.1 guest's protocol |
| G2 (renderer build) | done: CMake target `nbrender` in the Gradle build; decoders generated by `tools/emugen.py` |
| G3 (stream transport) | done: `run/gl` socket, descriptors handed over with `SCM_RIGHTS` |
| G4 (first frame) | done |
| G5 (surface lifecycle) | attach and detach on surface create and destroy; 50-cycle stress test passed 2026-12-15 |
| G7 | done as far as "Gallery starts". No GLES 2 test app was written |

Software rendering stays as the fallback (`nb-run` without `--gpu`,
`VmService` with extra `gpu=false`, or a phone where the renderer fails to
start). The test driver's `guest boot` uses it; the suites M1 to M4 run
in that mode.

Open, new cards:

**G9 — GLES 1 on the host** `[M]` — GLES 1.1 guest contexts raise `GL_INVALID_OPERATION` every frame and the boot animation is black. Find the failing call with `-PnbGlErrors`. *Done when:* the boot animation is visible. — *2026-11-30: the error was each frame's copy into the color buffer, refused when the window surface's format differed from the buffer's (renderer/README.md); fixed for every format pair. The boot animation is still to be checked.* *2026-12-15: it draws, on 4.4 (GLES 1) and 7.1 in GPU mode on the F3.*

**G11 — GPU mode in the test driver** `[S]` — *done 2026-12-07: in GPU mode screenshots come from the renderer, which reads back the frame the guest posted (`VmService` action `SHOT`, renderer/README.md), and from the guest's own `screencap` where that fails (it was black from Android 9 on until 2026-12-15: a color buffer the allocator service closed before SurfaceFlinger opened it, display-input.md section 9.4); `guest uitest` 7/7 in GPU mode on the F3 (7.1, 1080x2400). The UI test's gestures are scaled to the guest's screen, and the drawer check counts near-white pixels (a light wallpaper passed the old "light" test)* — Partly done: `nb.py guest boot --gpu` starts the guest through `VmService`; frames are counted in GPU mode. Missing: a screenshot from the renderer (`setPostCallback`), and with it the UI test's drawer check. *Done when:* `guest uitest` passes 7 of 7 in GPU mode.

**G12 — Gallery `GL error: 1282`** `[S]` — *explained 2026-12-14: not seen again. With a renderer that checks the host's GL error after every decoded call (`-PnbGlErrors`), Gallery on 7.1 and 4.4 (GPU, F3) showed albums, an album's thumbnails and a picture full-screen, swiped between pictures, and logged no GL error on either side. Most likely it was card G9's per-frame copy into a color buffer of another format, fixed 2026-11-30: the copy left `GL_INVALID_OPERATION` in the host context, and the guest's next `glGetError` returned it. Gallery's GL view asks for 8-8-8 without alpha (`GLRootView`, Android 4.1 and later), one of the format pairs that failed. Found on the way: on 4.4 in GPU mode the guest's `screencap` was blank and Recents had no thumbnails; fixed in the 4.4 ROM's gralloc (rom-build.md, `gralloc44.py`). `guest uitest` failed 4 of 7 on 4.4 with the old ROM as with the new one: it was written for 7.1's launcher. Since 2026-12-15 it also knows 4.4's (Launcher2's Apps button and drawer, Settings' SubSettings, the launcher found by the focused window): 7/7 on 4.4 and on 7.1* — Gallery's GL view logs an invalid operation while drawing. *Done when:* identified and fixed or explained.

**G15 — Software rendering for Android 8 and later** `[L]` — *done 2026-12-07 behind the host renderer (renderer/README.md): the renderer runs on SwiftShader's OpenGL ES when the GPU cannot run it, and for Android 8 and later with GPU rendering off. Nestbox's own Android 9 ROM, GPU setting off, boots to the launcher on the F3 and `guest uitest` passes 7/7 (at least 15 frames per second while scrolling at 1080x2400)* — From E9 (2026-11-29). SurfaceFlinger needs GLES 2 from Android 8 on; `libGLES_android` is GLES 1, and Android 9's SwiftShader builds for x86, x86_64 and 32-bit ARM only. Only phones whose GPU cannot run the renderer need it (the app falls back to software mode there). Options: a newer SwiftShader (arm64 through its LLVM backend) built into Nestbox's own ROMs, or a software GLES 2 behind the host renderer. *Done when:* the own Android 9 ROM boots to the launcher without `--gpu`.

### M4 (2026-11-26)

Exit check met on the software path: the guest's launcher is visible in
the app's `DisplayActivity`, touch and the Back/Home/Recents keys work,
and scrolling the guest's Settings list runs at 58–60 frames per second.
`python tools/nb.py guest test m4 --boot 2` passes 17 of 17 and
`python tools/nb.py guest uitest` 7 of 7; M1–M3 still pass.

**The plan changed.** M4 was planned around a GPU renderer (S6, G2–G4).
M3 left a guest that renders in software into an emulated framebuffer, so
M4 shows that framebuffer instead (spec `display-input.md`). The GPU cards
stay open: without them the guest has OpenGL ES 1 only.

| Card | State |
|---|---|
| G4 (first frame), G5 (surface lifecycle) | done on the software path: `DisplayActivity` maps the guest's framebuffer and draws it; it disconnects on stop and reconnects on start while the guest keeps running. The 50-cycle stress test of G5 was not run |
| G6 (pacing, metrics) | statistics overlay and log line in debuggable builds; no host vsync to the guest |
| N1 (evdev encoder) | done twice: `InputEncoder.kt` and `inputenc.rs`, both unit-tested; 64-bit and 32-bit event layouts |
| N2 (evdev device) | done: `/dev/input/event0`, present at boot (no hot-plug) |
| N3 (host input capture) | done over the supervisor's `host` socket, not AIDL: multi-touch, on-screen Back/Home/Recents, the phone's Back and volume keys |
| Z9 (emulated storage) | done: sdcardfs and bind mounts become marked symlinks (syscalls.md section 16); `/sdcard` works; the user unlocks and the launcher starts |
| K-cards (app) | early pieces: `VmService` (foreground service that runs the supervisor), a start/open/stop screen. No container manager, no ROM import |
| S6, G2, G3 | not started. Needed for OpenGL ES 2 and 3 in the guest |

Known problems:

- The guest's Gallery stops at start, as will anything that needs
  OpenGL ES 2 (card G7).
- The first `system_server` start still fails in most boots (card Z8;
  fixed 2026-12-14).
- Mode is fixed at 720×1280; no rotation.

New cards:

**G8 — Display mode from the container** `[S]` — **Done as part of K8 (2026-11-26).** Width, height and density from `container.json` instead of constants in `nb-abi/src/devipc.rs`; `ro.sf.lcd_density` to match. *Done when:* a container configured for 1080×1920 boots at that size.

**N4 — Input extras** `[M]` — Hot-plug of input devices, a physical-keyboard device, text from the host IME. *Done when:* typing on the phone's keyboard enters text in a guest text field.

### M3 (2026-11-26)

Exit check met: `python tools/nb.py guest test m3 --boot 2` passes 26 of 26
inside the app sandbox. The guest's framework boots to
`sys.boot_completed=1` in about 15 s; `pm list packages` lists 73
packages; `am start -W` starts the Settings app, whose activity is resumed
and whose window has focus; `am force-stop` and `settings put/get` work.
`python tools/nb.py guest screenshot` saves what the guest shows as a PNG
(it reads the framebuffer through root; the app will get it from the
supervisor in M4). `guest test m1` and `m2` still pass.

Graphics is the software path the emulator image falls back to without a
host GPU (`libGLES_android`, `gralloc.default`) drawing into an emulated
framebuffer. That is card Z4; M4 replaces it.

| Card | State |
|---|---|
| Z1 (zygote) | done. ART needed nothing new; zygote needed `getsockname` to report the guest path of its socket, and `PR_CAPBSET_DROP` to succeed |
| Z2 (system_server) | done. Needed `/dev/input` to exist, the emulator sensors HAL hidden, the pipe device, netlink route sockets, and binder flush on `close` (below) |
| Z3 (package scan, dexopt) | first boot scans all packages without fatal errors; dexopt runs with `interpret-only` (the image's `pm.dexopt.first-boot`). Second-boot speed not measured |
| Z4 (null display path) | done with an emulated `/dev/graphics/fb0` (syscalls.md section 15.1). No hwcomposer |
| Z5 (console) | partly: `nb.py guest script <file>` runs any shell script in the guest; `guest test` runs suites; `guest screenshot`. No interactive adb-style bridge |
| Z6, Z7 | not started. `guest test m3 --boot` is the boot test for now |
| G1 (pipe) | connection only: services `clipboard` and `qemud:fingerprintlisten` are held open, every other service gets end of file (syscalls.md section 15.2) |

Problems seen during boot, not fixed:

- **First `system_server` start fails** in most boots: `BatteryService` finds
  no `batteryproperties` service. `healthd` starts before `servicemanager`,
  gets `BR_DEAD_REPLY` for its first call to handle 0, and retries once a
  second; zygote preloads in 0.1 s here (seconds on real hardware), so
  `system_server` asks first. init restarts zygote and the second start
  succeeds, 5 s later. Card Z8 (fixed 2026-12-14: calls to handle 0 wait
  for the first context manager).
- **`vold` waited for FUSE forever** because `sdcard` cannot open
  `/dev/fuse`; that also kept the user locked and the launcher from
  starting. Fixed in M4 (card Z9).
- `netd` cannot use iptables (no netfilter for an app): every firewall rule
  fails, which is logged and ignored. No `eth0` exists, so `dhcpclient`
  restarts every 5 s. The guest has no network (M5).
- `debuggerd` refuses every crash dump (card C9).

New cards from this work:

**Z8 — Early-boot race for handle 0** `[S]` — *done 2026-12-14: the first option. The broker holds a synchronous call to handle 0 until the context's first context manager registers (binder-semantics.md section 5). It still happened before: 2 of 35 boots of 7.1 on the F3 started `system_server` twice (`BatteryService`: no `batteryproperties`). After: 30 of 30 boots once; a traced boot shows `healthd`'s ping held, then its `addService` at once. `guest test m2` 13/13, `e4 --gpu` 22/22, `e9 --gpu` 31/31, Android 11 boots and starts apps* — Decide between holding synchronous transactions to handle 0 while no context manager exists (SP6 section 5 would change), and delaying `zygote` until `batteryproperties` is registered. *Done when:* ten boots in a row show one `Entered the Android system server` each.

**D5 — Sensors** `[S]` (G1) — *2026-12-03 (sensors.md): the phone's accelerometer, gyroscope and magnetometer through the emulator's `qemud:sensors` protocol; Nestbox's own HAL (`guest/hal/sensors`) in the 4.4, 5.1 and 7.1 ROMs; the emulator's HAL no longer hidden; `guest sensortest` 15/15 on the F3 for 4.4, 5.1 and 7.1 (2026-12-04)* — Answer the emulator's `qemud:sensors` pipe service with an empty or synthetic sensor list, and stop hiding `sensors.ranchu.so`. *Done when:* `dumpsys sensorservice` lists the sensors and `system_server` stays up.

### M2 (2026-11-25)

Exit check met: `python tools/nb.py guest test m2 --boot` passes 13 of 13
inside the app sandbox. The guest's own `servicemanager` runs, `service list`
prints the registered services with their interface names, `dumpsys` works
(a descriptor passed through binder), and the service manager is told when a
service dies. `guest test m1` still passes 55 of 55.

| Card | State |
|---|---|
| SP5, SP6 | written from the implementation: `binder-wire.md`, `binder-semantics.md` |
| C10 (supervisor) | done: `nb-run run --boot` forks the guest and stays as its parent, sub-reaper and binder broker; SIGTERM to it stops the whole guest |
| B1–B5 (driver state machine) | done as one crate, `nb-binder`, a port of the Linux 3.18 driver; 7 scenario tests on the build machine. Protocol 8 only |
| B6, B7 (broker sockets, shim front end) | done, with a different design from the card texts: see SP5 section 4. The broker reads payloads with `process_vm_readv`; the receive buffer is a memfd; the guest's descriptor is an eventfd so `poll` works |
| B8 (trace) | `--trace-binder` prints one line per transaction; no decoder script |
| D2 (ashmem) | done as stateless memfds (`nb-shim/src/ashmem.rs`). Tested only through the guest's own services, not with a dedicated test binary |
| D1 (device table) | not built: the two emulated devices are special cases in `openat`. Build it when the third device arrives |
| I1 (init bring-up) | done: init runs all boot stages; guest logcat works. Details in SP2 section 13 |
| V8 (unix socket addresses) | `bind`/`connect`/`sendto` done; reverse translation and `sendmsg` open |
| C1 (credentials) | `capget`/`capset` and `SO_PEERCRED` translation added; privilege checks still absent |
| C4, C5 | static stand-ins: fixed `/proc/mounts`, `/proc/filesystems`, `/proc/cmdline`, `/proc/sys` overlay; no virtual mount table |
| D3 (property area, init sockets) | works as real files and sockets under the container's `/dev` |
| S6 | not started |

The image is 64-bit only (no `app_process32`), so the 32-bit shim is still
untested (card T3).

New cards from this work:

**B9 — Binder latency and load** `[M]` — A guest test binary that makes 10 000 synchronous calls and reports the round-trip time, plus a multi-threaded variant that forces `BR_SPAWN_LOOPER`. Add the scenario tests SP6 section 8 lists as missing. *Done when:* numbers are in SP5 and the tests pass.

**B10 — Per-thread poll and `O_NONBLOCK`** `[S]` — *`O_NONBLOCK` done 2026-12-07 (binder-wire.md section 6): `guest cprog b10` 9/9 on the F3; poll is still per process (SP6 section 7)* — SP5 section 6, SP6 section 7. *Done when:* a non-blocking read with no work returns `EAGAIN`.

**B11 — Protocol 7 and extra contexts** `[M]` — *contexts and Android 8 commands done 2026-11-28 (binder-wire.md, addendum B11); protocol 7 still open, needed for E4* — 32-bit binder structures for 32-bit-only ROMs; `hwbinder`/`vndbinder` contexts and the Android 8+ commands. Needed from M7. *Done when:* an Android 8 guest's `hwservicemanager` starts.

**C9 — `/proc/<pid>/status` and `stat` identity** `[M]` — *done 2026-12-07: the ids were fixed for E11 (fs.rs `open_status`); `tools/guest/c9.sh` (a shell killed with SIGSEGV) passes on 7.1, 9 and 13: `debuggerd` reports the crash and a tombstone is written. From Android 9 that needed `linkat` from an open `O_TMPFILE` (syscalls.md section 3)* — Present guest uid/gid (and pid 1 for init) in `/proc/<pid>/status`; `debuggerd` and `logd` read it. *Done when:* guest `debuggerd` accepts a crash request.

**C7 — brk arena** `[S]` — *done 2026-12-07 (syscalls.md section 12): `guest cprog c7` 13/13 on the F3, arm64 and arm32* — Emulate `brk` per SP2 section 9. *Done when:* a test program grows and shrinks the break.

**C8 — Zone protection and execmod fallback** `[M]` — Conditional traps for `mmap`/`munmap`/`mremap`/`mprotect` per SP2 sections 1.1 and 9. *Done when:* a test program cannot unmap the zone, and a file page modified then made executable works.

**V8 — Unix socket addresses** `[M]` — SP3 section 8. *Done when:* a guest client and server talk over `/dev/socket/test`, including a path longer than 107 bytes on the host.

**H4 — Guest pointer faults** `[M]` — *done 2026-12-07 (syscalls.md section 11): `nb.py guest cprog h4` 15/15 on the F3 in the 7.1 and 13 containers; the old shim died with SIGSEGV on the first check* — Make handler reads of guest memory return `EFAULT` instead of crashing. *Done when:* `open((char *)1, 0)` returns `EFAULT` in the guest.

**T3 — 32-bit guest smoke test** `[M]` — Fetch the API 24 armeabi-v7a image, run the M1 suite against it. *Done when:* the suite passes or failures are filed as cards.

**S4b — Child survival on battery** `[S]` — Repeat S4 for 30 minutes with the screen off and USB disconnected; read the result file afterwards. *Done when:* `docs/spikes/S4.md` is updated.

## M0 — Foundations and spikes

**F1 — Repo skeleton** `[S]` — Create the layout above, Cargo workspace, Gradle project (`minSdk 29`, Compose, one empty activity), `.editorconfig`, licence files, `rustfmt`/`clippy`/`ktlint` configs. *Done when:* `cargo build` and `./gradlew assembleDebug` succeed.

**F2 — `nb.py` driver** `[S]` (F1) — Python CLI with subcommands `doctor`, `build`, `push`, `test`, `logcat`, `shell`. Locates adb from `ANDROID_HOME` or the default SDK path. `doctor` prints ABI list, page size, kernel version, SDK level, phantom-process limit, root availability, free space. *Done when:* `nb.py doctor` prints all fields for the reference phone.

**F3 — Cross-compile pipeline** `[S]` (F1) — `nb.py build` runs `cargo ndk` for arm64 and arm32, copies outputs into `app/src/main/jniLibs/<abi>/` with `lib*.so` names, then Gradle. Manifest sets `extractNativeLibs=true`. The app is arm64; 32-bit programs are packaged in the same directory with a `_32` suffix. *Done when:* the APK contains `libnb_loader.so` and `libnb_loader_32.so` and both are present in `nativeLibraryDir` after install.

**F4 — CI** `[S]` (F3) — GitHub Actions: fmt, clippy, `cargo test`, `assembleDebug`, upload APK artifact. *Done when:* a push runs green.

**F5 — On-device test harness** `[M]` (F2) — `nb.py test` pushes a test binary, runs it in two modes: shell domain (`/data/local/tmp`) and app domain (`run-as` the debug APK), parses TAP output, returns non-zero on failure. *Done when:* a trivial passing and a failing test are reported correctly in both modes.

**S1 — Spike: exec and mmap policy** `[M]` (F5) — Test binary that, inside the app sandbox, tries: `execve` from app data, `execve` from `nativeLibraryDir`, `mmap(PROT_EXEC)` of an app-data file, `mprotect` W→X on a private file mapping, anonymous RWX. Repeat with APKs built at `targetSdk` 28, 29, 34 and 37 (note which fail to install). Collect AVC denials via root `dmesg`. *Done when:* `docs/spikes/S1.md` has the result matrix and a recommended `targetSdk`.

**S2 — Spike: seccomp trap cost** `[M]` (F5) — Install a filter trapping `getppid` unless IP is in a given range; measure ns per trapped call versus direct, on both ABIs, inside the app sandbox. Confirm the filter stacks with the zygote-installed app filter. *Done when:* `docs/spikes/S2.md` reports numbers and any blocked syscalls.

**S3 — Spike: filesystem capabilities** `[S]` (F5) — In app data: symlinks, hardlinks, `user.*` xattrs, FIFOs, unix sockets, `memfd_create`, `SCM_RIGHTS`, sparse files, max path length, case sensitivity. *Done when:* `docs/spikes/S3.md` lists each as works/fails.

**S4 — Spike: child process survival** `[S]` (F5) — Foreground service spawns 150 idle native children for 30 minutes with the screen off; record kills with the phantom limit at default and at max. *Done when:* `docs/spikes/S4.md` states the observed behaviour and required settings.

**S5 — Spike: obtain and unpack the API 25 arm64 image** `[M]` (F2) — Script that downloads the AOSP emulator `system-images;android-25;default;arm64-v8a` with `sdkmanager`, extracts `system.img` and `ramdisk.img` to a directory tree preserving symlinks, and records ownership and modes in a manifest file. Local development use only, never committed or redistributed. *Done when:* `nb.py rootfs fetch 25` produces a tar and a manifest. (Running a guest binary without the loader turned out to be impossible; see `docs/spikes/S5.md`.)

**S6 — Spike: host renderer choice** `[L]` (F3) — Try to build gfxstream's GLES decoder with the NDK for arm64 Android, driving the host's native EGL. Fall back to evaluating the legacy emugl `libOpenglRender`. Feed a recorded `opengles` pipe stream if available. *Done when:* `docs/spikes/S6.md` recommends one tree with a build recipe and a list of required patches.

**SP1–SP8 — Specs** `[L]` — One document each in `docs/specs/`. These block the milestone they belong to.

| ID | Spec | Contents |
|---|---|---|
| SP1 | `address-space.md` | Fixed shim address per ABI, loader hand-off registers, auxv entries, state memfd layout |
| SP2 | `syscalls.md` | Intercept set per ABI, per-syscall behaviour table, errno rules |
| SP3 | `paths.md` | Normalisation algorithm, binding table format, symlink rewriting, reverse translation |
| SP4 | `metadb.md` | Metadata xattr format, real-mode rules, creation and stat overlay, device-node placeholders |
| SP5 | `binder-wire.md` | Shim↔broker socket messages, buffer management, fd passing |
| SP6 | `binder-semantics.md` | Broker state machines: nodes, refs, transactions, threads, death |
| SP7 | `host-ipc.md` | AIDL between UI and `:vm`; supervisor control messages; pipe service names |
| SP8 | `container-layout.md` | On-disk layout of a container, ROM package format, manifest schema |

---

## M1 — Guest shell

**A1 — `nb-abi` constants** `[S]` (SP1, SP2) — Syscall numbers for arm64 and arm32, ioctl numbers, struct layouts (`stat`, `stat64`, `sigaction`, `ucontext`, `seccomp_data`) as `#[repr(C)]` types with size assertions. *Done when:* layout tests pass against values in the spec.

**L1 — ELF parser** `[S]` (A1) — `no_std` parser for ELF32 and ELF64 headers, program headers, `PT_INTERP`, `PT_LOAD`, `PT_GNU_STACK`. *Done when:* unit tests parse fixture binaries of both classes and reject truncated files.

**L2 — Segment mapper** `[M]` (L1, S1) — Map `PT_LOAD` segments with correct protections, bss zeroing, random base for PIE; file-backed path and anonymous-copy fallback selected by a flag. *Done when:* on-device test maps a static hello binary and reports expected segment addresses.

**L3 — Stack and auxv builder** `[M]` (L1) — Build initial stack: argc, argv, envp, auxv (`AT_PHDR`, `AT_ENTRY`, `AT_BASE`, `AT_RANDOM`, `AT_PAGESZ`, `AT_EXECFN`, `AT_SECURE=0`, plus the Nestbox entry-table tag). *Done when:* unit test compares generated stack bytes with a golden image.

**L4 — Loader entry and jump** `[L]` (L2, L3, SP1) — `_start` in assembly for both ABIs, raw-syscall layer, map the zone areas and load process state per SP1, load interpreter if present, call shim init, jump to entry. *Done when:* a static and a dynamically linked guest binary print hello in shell-domain and app-domain tests.

**L5 — Script and error handling** `[S]` (L4) — `#!` interpreter lines (one optional argument), correct `errno` for missing file, non-ELF, wrong class (re-exec the other ABI's loader). *Done when:* tests for each case pass.

**H1 — BPF filter generator** `[M]` (A1, SP2) — Build the seccomp program from a table: arch check, IP-range allow, per-syscall trap, `ioctl` request-number matching. Pure function returning `Vec<sock_filter>`. *Done when:* unit tests run the program in a small BPF interpreter against sample `seccomp_data` and get the expected verdicts.

**H2 — SIGSYS trampoline** `[L]` (H1, SP1) — Install filter and handler; decode `ucontext` on both ABIs; dispatch to a handler table; write return value; passthrough syscall stub located inside the allowed IP range. No allocation, no TLS dependence. *Done when:* on-device test traps `getppid` and returns a fake value from threads and after `fork`.

**H3 — Signal protection** `[M]` (H2) — Intercept `rt_sigaction`, `rt_sigprocmask`, `sigaltstack` so guests cannot block or replace `SIGSYS`; report the guest's own view back consistently. *Done when:* a test binary that blocks all signals and installs a `SIGSYS` handler still has syscalls intercepted.

**V1 — Path normaliser** `[S]` (SP3) — `no_std` function: guest path + cwd → normalised guest path, fixed buffer, handles `.`, `..` clamped at root, repeated slashes, trailing slash. *Done when:* table-driven unit tests from the spec pass.

**V2 — Binding table** `[S]` (V1, SP3) — Longest-prefix match of guest path to host path; reverse lookup; loaded from the state memfd. *Done when:* unit tests cover overlap, exact match, reverse mapping.

**V3 — Path syscalls, group 1** `[M]` (H2, V2) — `openat`, `faccessat`, `newfstatat`/`fstatat64`, `readlinkat`, `execve`, `chdir`, `getcwd`, `statfs`. Handles `dirfd` by resolving through `/proc/self/fd`. *Done when:* `nb-testbins/path1` passes on device.

**V4 — Path syscalls, group 2** `[M]` (V3) — `mkdirat`, `unlinkat`, `renameat(2)`, `linkat` emulated per SP3 (real hard links are denied), `symlinkat` with target rewriting, `fchmodat`, `fchownat`, `utimensat`, `mknodat`, `truncate`, xattr calls, `inotify_add_watch`, unix-socket `bind`/`connect` address rewriting. *Done when:* `path2` passes.

**V5 — 32-bit legacy syscalls** `[S]` (V4) — arm32-only variants (`open`, `stat64`, `lstat64`, `access`, `mkdir`, `rename`, ...) mapped onto the common implementations. *Done when:* arm32 builds of `path1`/`path2` pass.

**V6 — `/proc` self-view fixes** `[M]` (V3) — Reverse-translate `readlink` on `/proc/self/exe`, `/proc/<pid>/exe`, `/proc/*/cwd`, `/proc/*/fd/*`; present guest argv in `/proc/self/cmdline`. *Done when:* test binary sees guest paths only.

**V7 — exec via loader** `[M]` (L5, V3) — `execve`/`execveat` handler rewrites to the loader of the right ABI, passes state memfd, preserves `argv[0]` and close-on-exec semantics. *Done when:* guest `sh -c 'toybox ls /system/bin | toybox wc -l'` works.

**U1 — Rootfs extractor** `[S]` (SP8, S5) — Host-side Rust: unpack `tar.zst` into a container directory, store absolute symlinks per SP3 section 5 (plus the fix-up pass for a moved container), write ownership and modes as metadata xattrs, widen real modes. *Done when:* unit test on a fixture archive checks tree and metadata.

**U2 — Minimal supervisor** `[M]` (L4, U1) — Create container directory structure, state memfd, bindings; spawn one guest command with stdio attached; wait and return exit code. CLI wrapper for tests. *Done when:* `nb.py guest-sh` gives an interactive guest shell in the app sandbox.

**T1 — Shell conformance suite** `[S]` (U2) — Script run inside the guest exercising toybox file commands, pipes, symlinks, `cd`/`pwd`, long paths, permissions as seen by `ls -l`. *Done when:* suite passes and is wired into `nb.py test m1`.

---

## M2 — Init and binder

**C1 — Virtual credentials** `[M]` (H2, SP2) — `getuid` family, `setuid`/`setresuid`/`setgroups`, `capget`/`capset`, `prctl` capability and securebits calls, stored in per-process state and carried across exec. *Done when:* test binary drops from 0 to 1000 and sees consistent ids, including after exec.

**C2 — Metadata codec and default rules** `[S]` (SP4) — Implement the SP4 section 10 API in `nb-abi`: encode and decode the `user.nb` xattr value, `real_mode`. Pure functions. *Done when:* round-trip, bad-length and real-mode unit tests pass.

**C3 — Metadata writes and stat patching** `[M]` (C2, V4) — `chown`/`chmod`/`mknod` write the xattr while keeping real mode bits owner-accessible; device nodes become placeholder files; all `stat` variants overlay fake values; `access` checks use virtual credentials. *Done when:* `ls -l /system/bin` in the guest matches the image manifest.

**C4 — Fake privileged syscalls** `[S]` (H2, SP2) — `mount`, `umount2`, `chroot`, `pivot_root`, `unshare`, `setns`, `reboot` (signals supervisor), `sethostname`, `setpriority` failures masked, `swapon`, `init_module`. Virtual mount table for `/proc/mounts`. *Done when:* test binary calls each and gets the specified result.

**C5 — Synthesized proc and sys files** `[M]` (V3, C4) — Overlay mechanism serving generated content from memfds for a table of paths: `/proc/cmdline`, `/proc/mounts`, `/proc/self/mountinfo`, `/sys/class/power_supply/*`, `/sys/fs/selinux` absent, writable no-op sinks for `/proc/sys/*` and cgroup files. *Done when:* guest `cat` shows the generated content.

**C6 — PID 1 and process confinement** `[M]` (C1) — Container init sees `getpid()==1` and `getppid()==0`; `kill`/`tgkill` to pid 1 map to it; `kill(-1)` and process-group kills are limited to container members tracked by the supervisor. *Done when:* test binary verifies both and a stray `kill -9 -1` leaves `:vm` alive.

**D1 — Device dispatch table** `[S]` (V3, SP2) — `open` of guest `/dev/*` routed to: host passthrough, container file, or an emulation constructor returning an fd; fd kind tracked in a small per-process table surviving `dup`/`close`/exec. *Done when:* unit tests of the table and an on-device open of `/dev/null` and a dummy emulated node pass.

**D2 — ashmem emulation** `[S]` (D1) — memfd-backed; `ASHMEM_SET_NAME`, `SET_SIZE`, `GET_SIZE`, `SET_PROT_MASK`, `PIN`/`UNPIN`, `GET_PIN_STATUS`, `PURGE_ALL_CACHES`; both ABIs. *Done when:* guest `libcutils` ashmem test binary passes.

**D3 — Property area and init sockets** `[S]` (D1) — Ensure `/dev/__properties__` and `/dev/socket` map to container directories with correct fake ownership; `ANDROID_PROPERTY_WORKSPACE` and `ANDROID_SOCKET_*` env inheritance works through the loader. *Done when:* guest `setprop`/`getprop` round-trip after init starts property service.

**D4 — Legacy devices** `[S]` (D1) — `/dev/alarm` on timerfd, `/dev/log/{main,system,events,radio}` ring buffers in the supervisor. Needed for Android ≤5.x; build now, enable by ROM profile. *Done when:* unit tests of ioctl mapping pass.

**B1 — Binder wire types** `[S]` (SP5, A1) — `#[repr(C)]` definitions of UAPI binder structs and command codes for protocol 7 and 8, with parsers and encoders over byte slices. *Done when:* round-trip and golden-byte tests pass.

**B2 — Broker: nodes, refs, handles** `[L]` (SP6, B1) — Core data model with strong/weak counting, per-process handle allocation, context manager slot (handle 0). Pure logic. *Done when:* table-driven tests from the spec pass.

**B3 — Broker: transactions** `[L]` (B2) — Synchronous call/reply, one-way queues per node, nested transactions returning to the originating thread, object translation in the offsets array (binder ↔ handle, fd objects), `BR_DEAD_REPLY`/`BR_FAILED_REPLY` paths. *Done when:* scenario tests with simulated processes pass, including nested callbacks.

**B4 — Broker: threads and looper** `[M]` (B3) — `BC_ENTER_LOOPER`, `BC_REGISTER_LOOPER`, `BR_SPAWN_LOOPER`, `BINDER_SET_MAX_THREADS`, work selection between thread and process queues, `BINDER_THREAD_EXIT`. *Done when:* tests show spawn requests when all loopers are busy.

**B5 — Broker: death and cleanup** `[M]` (B3) — `BC_REQUEST_DEATH_NOTIFICATION`, `BC_CLEAR_DEATH_NOTIFICATION`, `BR_DEAD_BINDER`, process exit cleanup, pending transaction failure. *Done when:* tests kill a simulated server and clients get notifications and failed replies.

**B6 — Broker socket server** `[M]` (B3, SP5) — Unix `SOCK_SEQPACKET` listener in the supervisor, one connection per guest process per context, `SCM_RIGHTS` transfer, peer exit detection. *Done when:* two host-side test clients complete a transaction with an fd through real sockets.

**B7 — Shim binder front end** `[L]` (D1, B6) — `open` returns the broker socket; `mmap` on it reserves the receive area; `BINDER_WRITE_READ` splits the write buffer into messages and fills the read buffer; `BINDER_VERSION`, `SET_MAX_THREADS`, `SET_CONTEXT_MGR`, `THREAD_EXIT`; buffer allocator with `BC_FREE_BUFFER`; fd stays pollable. *Done when:* guest `servicemanager` starts and guest `service list` returns.

**B8 — Binder trace tool** `[S]` (B6) — Supervisor option to log every transaction (pid, code, target, size) to a file, plus a decoder script. *Done when:* trace of `service list` is readable.

**I1 — Guest init bring-up** `[L]` (C1–C6, D1–D3) — Run the image's own `/init` under the shim. Iterate on failures using root `strace` and logs; add missing syscall behaviours to SP2 and file follow-up cards rather than patching ad hoc. Provide an `nbox` init `.rc` overlay and `ro.kernel.qemu`-style boot properties. *Done when:* init reaches `class_start main` and `getprop init.svc.servicemanager` is `running`.

---

## M3 — Headless boot

**Z1 — Zygote start** `[L]` (I1, B7) — Get `app_process64` to preload and listen on the zygote socket. Fix what it needs: ART JIT mappings (W^X path), `/proc/self/maps` expectations, mount-namespace calls, `setrlimit`, `prctl` variants. *Done when:* logcat shows zygote preload complete.

**Z2 — system_server start** `[L]` (Z1) — Fork of system_server succeeds, core services register. Stub or disable services with no backing yet via properties (`config.disable_*`, `ro.radio.noril`). Track each failure as a card. *Done when:* `service list` shows `activity`, `package`, `window`.

**Z3 — Package scan and dexopt** `[M]` (Z2, C3) — `installd` works with fake ownership; dex2oat runs through the loader; `/data` permissions consistent. *Done when:* first boot completes package scan without fatal errors and a second boot is faster.

**Z4 — Null display path** `[M]` (Z2) — Temporary: goldfish pipe service `opengles` absent → configure the image for its software fallback or a stub HWC so SurfaceFlinger starts with a fixed 720×1280 mode. *Done when:* `sys.boot_completed=1`.

**Z5 — Guest console and adb-style bridge** `[S]` (U2) — `nb.py guest-sh` attaches a shell in a running container with correct environment; `nb.py guest-logcat`. *Done when:* `am start` and `pm list packages` work from the PC.

**Z6 — Boot regression test** `[S]` (Z5) — `nb.py test boot` starts the container, waits for `sys.boot_completed`, records time and peak RSS, shuts down, fails on timeout. *Done when:* it runs in under 3 minutes on the reference phone.

**Z7 — Shutdown and crash handling** `[M]` (C6) — Clean stop (guest `reboot -p` → supervisor), forced stop, orphan reaping, stale socket cleanup, crash of `:vm` leaves the container restartable. *Done when:* 20 start/stop cycles leave no stray processes.

---

## M4 — Pixels and touch

**G1 — Pipe multiplexer** `[M]` (D1, SP7) — Emulate `/dev/qemu_pipe` and `/dev/goldfish_pipe`: on first write parse `pipe:<service>`, connect the fd to the host service socket; registry of services in the supervisor. *Done when:* a guest test client echoes through a dummy service.

**G2 — Renderer build** `[L]` (S6) — Chosen renderer tree built as `librenderer.so` for arm64 with CMake in the Gradle build; C API: `create(ANativeWindow*, w, h)`, `attach_stream(fd)`, `destroy()`. *Done when:* library loads in the app and creates an EGL context on the passed surface.

**G3 — Stream transport** `[M]` (G1, G2) — Connect `opengles` pipe connections to renderer threads, one per guest connection; handle disconnects. *Done when:* guest `surfaceflinger` completes its EGL init handshake according to renderer logs.

**G4 — First frame** `[L]` (G3, Z2) — Guest gralloc/HWC from the image post color buffers; host presents to the `Surface`. Fix format and rotation issues. *Done when:* the boot animation, then the launcher, appears in `DisplayActivity`.

**G5 — Surface lifecycle** `[M]` (G4) — *done 2026-12-15: 50 cycles of opening the display and pressing the phone's Home key with 7.1 running in GPU mode on the F3 (`build/g5cycle.sh`): the display came up all 50 times, the `:vm` process kept its pid (no renderer crash), its `gpumem_mapped` stayed at 55-57 MB, and the guest was still booted and drawing afterwards* — Detach on activity stop, reattach on start, resize and rotation, guest display stays alive while detached. *Done when:* 50 background/foreground cycles without a renderer crash.

**G6 — Frame pacing and metrics** `[M]` (G4) — Vsync signal to the guest from host `Choreographer`; fps and frame-time overlay in debug builds. *Done when:* launcher scrolling holds ≥30 fps and the overlay reports it.

**N1 — evdev encoder** `[S]` (SP7) — Pure function: touch state changes → multitouch protocol B `input_event` sequences; key events; both 32-bit and 64-bit struct layouts. *Done when:* golden-sequence unit tests pass.

**N2 — evdev device emulation** `[M]` (D1, N1) — `/dev/input/event0` fd, `EVIOCGVERSION`, `EVIOCGID`, `EVIOCGNAME`, `EVIOCGBIT`, `EVIOCGABS`, `EVIOCGPROP`; `/dev/input` directory listing and inotify behaviour expected by EventHub; matching `.idc` and keylayout files in the overlay. *Done when:* guest `getevent -lp` lists the virtual touchscreen.

**N3 — Host input capture** `[S]` (N2, K3) — `DisplayActivity` forwards `MotionEvent` (multi-pointer, scaled to guest resolution) and `KeyEvent`, plus on-screen Back/Home/Recents, over the AIDL to the supervisor. *Done when:* guest launcher responds to taps, swipes and pinch.

---

## M5 — Daily-usable alpha

**W1 — dnsproxyd service** `[M]` (D3) — Implement the `dnsproxyd` socket protocol (`getaddrinfo`, `gethostbyname`, `gethostbyaddr`) in the supervisor using the host resolver. *Done when:* guest `ping -c1 example.org` resolves.

**W2 — netd and fwmarkd stubs** `[M]` (W1) — Accept and positively answer the command set system_server sends at boot (text protocol for ≤8.x); `fwmarkd` no-op. *Done when:* no netd timeouts in guest logcat.

**W3 — Connectivity presence** `[L]` (W2, Z2) — Make the guest report a connected network: overlay APK or framework patch registering a `NetworkAgent` with addresses mirrored from the host; updates on host connectivity change. *Done when:* the guest browser loads a page and `ConnectivityManager.getActiveNetwork()` is non-null.

**X1 — Audio out** `[M]` (G1) — Host AAudio sink fed by a pipe service; guest side uses the image's goldfish audio path if it can be redirected, otherwise leave silent until R6. *Done when:* a guest test tone is audible, or the limitation is documented in the card result.

**X2 — APK install and file exchange** `[S]` (Z5) — Host UI action "Install APK into guest" copies the file into the container and calls guest `pm install`; shared folder mapped at `/sdcard/Shared`. *Done when:* an APK picked in the host file picker appears in the guest launcher.

**X3 — Clipboard and IME basics** `[M]` (N3) — Hardware-keyboard key mapping for text, host→guest paste action. *Done when:* text can be typed and pasted into a guest text field.

**K1 — AIDL contract** `[S]` (SP7) — `IVmService`, `IVmCallback` AIDL files and Kotlin wrappers exactly per spec. *Done when:* module compiles and a fake service passes binder round-trip tests.

**K2 — VM foreground service** `[M]` (K1, U2) — `:vm` process service, notification, JNI bindings to `nb-host`, state machine `Stopped → Starting → Running → Stopping`. *Done when:* instrumentation test starts and stops a container.

**K3 — DisplayActivity** `[S]` (K1) — Full-screen `SurfaceView`, passes `Surface` to the service, immersive mode, nav buttons overlay, rotation handling. *Done when:* works against the fake service showing a test pattern.

**K4 — VM list and creation UI** `[S]` (K1) — Compose screens: list, create (pick ROM, resolution, DPI, RAM hint), delete, storage usage. *Done when:* UI tests pass against a fake repository.

**K5 — ROM manager** `[M]` (SP8, U1) — Import ROM package from file or URL, verify SHA-256 and minisign signature, extract with progress, list installed ROMs. *Done when:* unit tests cover corrupt, unsigned and valid packages.

**K6 — Onboarding and device checks** `[S]` (F2 logic) — ABI, page size, free space, phantom-process limit; fix via root or Shizuku, else show the adb command; battery-optimisation exemption prompt. *Done when:* each check has a UI test with pass and fail states.

**K7 — Settings and logs** `[S]` (K2) — Per-VM settings, export of supervisor and guest logs to a zip, licences screen. *Done when:* exported zip contains both logs.

**K8 — Display mode per virtual phone** `[M]` (K4, D-cards) — Resolution and DPI chosen at creation (`container.json` `display`) and used everywhere the runtime now has 720 × 1280 at 320 dpi built in: `nb-abi` FB constants, the shim's framebuffer and evdev axes, the renderer's start size, `qemu.sf.lcd_density`. *Done when:* a 1080 × 1920 / 420 dpi phone boots and touch lands where tapped.

**T2 — App compatibility list** `[S]` (M5 features) — Script installing a fixed list of open-source APKs (F-Droid client, a browser, a game using GLES2, a video player) and launching each; screenshots collected. *Done when:* report generated by `nb.py test apps`.

---

## M6 — Own ROM (parallel track, Linux machine)

**R1 — Build container for AOSP 7.1.2** `[M]` — Dockerfile (Ubuntu 16.04, OpenJDK 8, repo), scripts `guest/build.sh sync|build|package`. *Done when:* stock `aosp_arm64-eng` builds.

**R2 — `nbox_arm64` device tree** `[M]` (R1) — *done 2026-11-27* — Derived from the goldfish/ranchu emulator device: arm64 with arm32 secondary ABI, no kernel, no recovery, SELinux disabled, `fstab` empty, init `.rc` trimmed (no ueventd coldboot, no mounts). *Done when:* image boots under Nestbox to the launcher.

**R3 — ROM packaging** `[S]` (R2, SP8) — *done 2026-11-27* — Produce `tar.zst` + manifest (ownership, modes, version, ABI list) + minisign signature. *Done when:* K5 imports the package.

**R4 — Fast path: libc** `[L]` (R2, SP1) — *done 2026-11-27* — Patch bionic syscall wrappers for path and id calls to call the shim entry table directly when the auxv tag is present. *Done when:* trap count during boot drops by >80% (measured with the shim's counters) and all suites still pass.

**R5 — Fast path: binder and ashmem** `[L]` (R4) — *done 2026-11-27, redefined by its benchmark (rom-build.md sections 6.1, 6.2): no libbinder shortcut (R4 already covers its ioctls); instead the 32-bit buffer leak fixed and `BR_TRANSACTION_COMPLETE` deferred as in Linux 4.14, binder +18 to 24% (64-bit) and 22% (32-bit) on top of R4; the rest is wake-up cost in the kernel, see 6.2* — *benchmark first (2026-11-27, rom-build.md section 6.1): R4's `ioctl` fast path already gives binder +15 to 24% (64-bit); a libbinder shortcut would add little; the cost is the broker round trip (~240 µs). 32-bit binder was 6-7x slower: receive buffers leaked (a sign-extended map address in the shim); fixed, now 7,600/s against 64-bit's 8,400* — `libbinder` and `libcutils` call shim entries directly. *Done when:* binder round-trip benchmark improves and is recorded.

**R6 — `audio.primary.nbox` HAL** `[M]` (R2, X1) — *done 2026-11-27 except the hand check with the real microphone (audio.md section 5)* — Output and input streams over the audio pipe service. *Done when:* guest media playback is audible and the mic records.

**R7 — Guest additions** `[M]` (R2) — *done 2026-11-27: 8.5 s cold boot (rom-build.md section 7)* — Clipboard link to the host (`HostClipboardMonitor` from AOSP 8.0 into 7.1.2's `ClipboardService`; `guest keytest` passes), network agent component from W3 built into the ROM, default launcher config, `su` binary toggle, boot animation, removal of telephony/Bluetooth/NFC services. *Done when:* cold boot under 25 s on the reference phone.

**R8 — Release pipeline** `[M]` (R3, F4) — *done 2026-11-28; 0.1.0 published (release.md)* — Signed APK and ROM published to GitHub Releases; reproducible-build notes for F-Droid; update check is manual only. *Done when:* a tagged build produces all artifacts.

---

## M7 — More guest versions

One sub-track per version; each follows R1–R3, R7 plus the listed specifics.

**E9 — Android 9** `[L]` — **Done 2026-11-29.** *Google's image boots (2026-11-28) and Nestbox's own ROM `nbox9_arm64` is built, imported, tested and checked on screen (2026-11-29, rom-build.md section 8). Follow-ups: an intermittent first-boot system_server crash (watched, see the M7 entry), software rendering (card G15). See the M7 entry at the top* — hwbinder and vndbinder contexts in broker and shim; binderized HAL services; `linker` namespaces config; netd over binder (`INetd` stub service).

**E5 — Android 5.1** `[L]` — *2026-11-30: Google's image and Nestbox's own 5.1 ROM (`nbox-5-1-arm64`) boot with network, storage, sound and app installs (see the M7 entry at the top); done* — `/dev/alarm`; older `init`; ART first generation; 64-bit and 32-bit zygotes.

**E4 — Android 4.4** `[L]` — *2026-12-01: Google's image boots to the Launcher, stable on one CPU; see the M7 entry at the top* — 32-bit only; Dalvik; `/dev/log` logger; binder protocol 7; hosts without 32-bit support are refused in onboarding.

**E11 — Android 11–13** `[L]` — *2026-12-05: Google's Android 11 emulator image (arm64) boots on the F3 to Launcher3 with GPU rendering, user 0 unlocked, no dialogs, no crash loops; its RIL runs without a modem (out of service). 2026-12-06: Android 12's and 13's images boot to Launcher3 too (GPU mode; see the M7 entries at the top)* — Flattened APEX build flag; `apexd` and `linkerconfig` handling; `memfd` already native; scoped storage FUSE daemon disabled in favour of direct paths.

**E0 — Per-version profile mechanism** `[M]` (before any of the above) — *done 2026-11-28 (container-layout.md section 2.1)* — ROM manifest selects shim behaviours (legacy devices, binder contexts, boot properties). *Done when:* Android 7.1 runs through the profile path with no behaviour change.

---

## M8 — Polish backlog (unordered)

`P1` Vulkan via gfxstream · `P2` sensors and GPS through `qemud` pipe services · `P3` camera HAL bridged to Camera2 · `P4` bidirectional clipboard · `P5` multiple simultaneous containers (*done 2026-12-20: up to three, one slot process each, host-ipc.md section 2*) · `P6` floating window and picture-in-picture · `P7` guest notifications mirrored to host · `P8` launcher shortcuts to guest apps · `P9` snapshots and container export/import · `P10` gamepad and mouse · `P11` 16K-page host support · `P12` translations

## M9 — Root fast mode (optional)

**O1** `[L]` — Supervisor started through `su`: private binderfs mount for real binder devices, real UID switching, shim kept for path translation and for blocking `reboot`, global `kill`, `/sys` and `/proc/sys` writes. *Done when:* the same ROM boots in both modes and the binder benchmark matches native.

## M10 — 32-bit apps on 64-bit-only phones

Spec: `docs/specs/arm32-translation.md`. Every 32-bit guest process runs
under `nb-a32`, a 64-bit host program with a Dynarmic JIT that runs the
guest and Nestbox's unchanged arm32 shim, and stands in for the kernel's
arm32 compat layer. Developed on the F3 with translation forced, then
checked on the F6. Dynarmic is a new dependency: approve before Y0.

**Y0 — Spike: Dynarmic in a static arm64 program** `[L]` — *2026-12-02: passes on the F3 (4.4's linker, libc, mksh and toolbox, static bionic, under the zone filter; translated 3.3–3.6× native 32-bit time; spec section 6); the F6 run is open* — Build Dynarmic (A32 frontend, arm64 backend) with the NDK into a static non-PIE executable linked at `0x30_0000_0000`; reserve the arena; load a static 32-bit `nb-testbins` program and Android's 32-bit `linker` + `toybox` from the 7.1 ROM, handle `SVC` with a minimal syscall table (`write`, `exit_group`, `mmap2`, `brk`, `openat`, `read`, `close`, `set_tls`), run under the guest seccomp filter with a third allowed range. Measure a Dhrystone-style loop against native 32-bit on the F3. *Done when:* `toybox echo` and `toybox ls /` print on the F3 and the F6, Thumb-2 included, and the speed ratio is recorded in the spec.

**Y1 — Shared filter rules and process-state fields** `[M]` (Y0) — *done 2026-12-02: `ZONE_BASE_A32` as a second untrapped arm64 range, `ProcState` version 4 (`a32`, `translate32`), `nb-run --translate32`, `nb.py build` packages `libnb_a32.so`; the trap lists stay in the shim, nb-a32 runs the shim's own BPF program (spec 3.1); e4 22/22 natively* — Move `TRAPS_A32`/`CONDS_A32` to `nb-abi`; add the third filter range, `translate32` and the `nb-a32` path to `ProcState` (version bump, SP1 section 4); the supervisor fills them. *Done when:* `cargo test` covers the filter decision table and native runs are unchanged (`m5`, `e4` on the F3).

**Y2 — `nb-a32` memory and process start** `[L]` (Y1) — *done 2026-12-02 (spec section 7): arena with the guest's map and protections, mmap family, vectors page, `/proc/self/maps`, the arm32 loader and shim start under `nb-a32` in a container* — Arena map and compat `mmap`/`munmap`/`mprotect`/`mremap`/`brk` rules, `MAP_FIXED` file and shared mappings, auxv and HWCAPs, kuser helper page, `set_tls`/TPIDRURO, `cacheflush` invalidation, loading `libnb_loader_32.so` as the first guest image with SP1's exec convention, `/proc/self/maps` rewriting. *Done when:* the arm32 loader starts a 32-bit `nb-testbins` program through the arm32 shim under `nb-a32` (shim path translation working: it opens a file by guest path).

**Y3 — Compat syscall layer and differential tests** `[L]` (Y2) — *done 2026-12-02: `nb.py test a32`, four programs, 110 checks, identical natively and translated on the F3* — The table and structure conversions of spec section 3.4 and the `ioctl` rules; 32-bit conformance programs in `nb-testbins`; `nb.py test a32` runs each natively and under `nb-a32` on the F3 and compares output. *Done when:* all programs match.

**Y4 — Threads** `[L]` (Y3) — *done 2026-12-02: one `Jit` per thread, shared exclusive monitor, robust lists, cross-process futex and atomics* — `clone` threads with one `Jit` each, shared exclusive monitor, `set_tid_address`, robust lists walked by `nb-a32`, `exit` vs `exit_group`, futexes on shared memory across processes. *Done when:* the thread and futex conformance programs match native, including a cross-process futex over ashmem.

**Y5 — Signals** `[L]` (Y4) — *done 2026-12-02 except ART's NPE check, which needs a translated Android (Y8): dispositions and masks mirrored onto the host, safe syscalls, arm32 frames, precise faults (Dynarmic patch 0001), the shim's SIGSYS* — Guest dispositions, masks and alternate stacks; arm32 `rt_sigframe` with VFP state; `sigreturn`; `EINTR`/`SA_RESTART`; precise synchronous faults through Dynarmic memory aborts; the shim's `SIGSYS` from the filter table; the entry table fast path. *Done when:* signal conformance programs match native, and a null dereference in a 32-bit ART test app becomes a `NullPointerException`.

**Y6 — fork and exec** `[M]` (Y5) — *done 2026-12-02: the shim and the supervisor start 32-bit programs under `nb-a32`; a translated 32-bit sh runs 32-bit and 64-bit programs (`tools/guest/a32.sh`)* — Real `fork` with the arena and caches; `vfork` as fork; the shim's `execve` and the supervisor's first spawn choose `nb-a32` for 32-bit targets on translating hosts; 64-bit targets run natively. *Done when:* a 32-bit shell runs 32-bit and 64-bit programs from a script under forced translation.

**Y7 — App: decide and allow** `[M]` (Y6) — *done 2026-12-02: `Vm.translate32`/`canTranslate32`, the setting (`translate32`), the refusal only without `nb-a32`, the phone check text; HomeScreenTest, SettingsTest, ChecksScreenTest and VmServiceTest pass on the F3* — `translate32` from `Build.SUPPORTED_32_BIT_ABIS`, the "Translate 32-bit code" setting (settings-logs.md), remove the 64-bit-only refusal (VmService, home screen mark, container-layout.md section 3) behind a check that `nb-a32` is in the APK; onboarding text. *Done when:* `HomeScreenTest` and `VmServiceTest` cover both kinds of phone and the setting.

**Y8 — Android bring-up** `[L]` (Y7) — *done on the F3 2026-12-02 (spec section 8): 4.4 all translated passes `e4` (software and GPU), `installtest`, `audiotest`, `keytest`; 7.1 with the 32-bit zygote translated passes `m1`–`m5` and `guest app32test` (`testapps/hello32`, GLES2 from native code); the same on the F6 2026-12-03, with Y10's protection on (64-bit-only kernel: `nb-a32` emulates `PER_LINUX32`)* — With translation forced on the F3: Nestbox's 4.4 ROM (all translated), then the 7.1 ROM (32-bit zygote translated); fix what breaks in `nb-a32` (never in the guest). Then the same on the F6. *Done when:* `e4`, `installtest`, `audiotest`, `keytest` pass on 4.4, the 7.1 suites pass with a 32-bit-only app installed and started, and a 32-bit GLES2 game draws, on both phones.

**Y9 — Speed** `[L]` (Y8) — *done 2026-12-02 (spec section 9): syscalls in the JIT callback, cached seccomp verdicts, invalidation only of executable ranges, fast dispatch (Dynarmic patch 0002), 128 MB code caches; cold start 5.1 s → 3.75 s (native 0.44 s), translation-bound: shared and persistent code caches are the next steps* — Benchmarks: syscall round trip, binder round trip, app start, a game's frame time, each translated vs native 32-bit on the F3 and translated on the F6; then tuning (Dynarmic options, cache sizes, cheap `clock_gettime`, block linking, a persistent cache if worth it). *Done when:* numbers and choices are recorded in the spec.

**Y10 — Code written without cacheflush** `[M]` (Y8) — *done 2026-12-02 (spec section 10), on by default: writable executable pages that code was translated from are write-protected and a write drops their code; `nb-a32`'s own writes into such pages are caught by its fault handler (the cause of the 4.4 boot failure); `t_selfmod` passes translated, 20 µs per rewrite and call; 4.4 and 7.1 suites pass translated with it, boot time unchanged; `a32-no-smc` in the container turns it off* — Write-protect guest pages that hold translated code and invalidate on write, for guest JITs that never call `cacheflush` (old Unity Mono). *Done when:* a test program that patches its own code without `cacheflush` runs correctly, at a recorded cost.
