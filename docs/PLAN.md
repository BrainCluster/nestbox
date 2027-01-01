# Nestbox — open-source userspace Android container

Working name only; rename freely. This file is the architecture and roadmap.
Task cards for implementers are in [TASKS.md](TASKS.md).

## 1. Goal

An Android app that boots a complete older Android system (init, zygote,
system_server, launcher, apps) as ordinary processes inside its own sandbox,
without root, in the style of VMOS and Virtual Master.

Hard requirements:

- Fully open source, no accounts, no ads, no subscriptions, no telemetry.
- Distributed outside Play (GitHub Releases, F-Droid, Obtainium).
- Runs older Android versions as guests. Android 7.1 first, then 9, 5.1, 4.4, 11+.
- Works without root. Root is used for debugging and, later, an optional fast mode.

Non-goals:

- It is not a security sandbox. Every guest process runs as the host app's
  UID, so guest apps are not isolated from each other or from the app's data.
- No x86 guests, no Play Services shipped (users may install microG themselves).

## 2. Reference device (probed over adb on 2026-11-25)

| Fact | Value | Consequence |
|---|---|---|
| Device | POCO F3 `alioth`, Snapdragon 870, 6 GB RAM | Mid-range budget for RAM: one guest at a time |
| Host OS | LineageOS 24.0 nightly, Android 17, SDK 37 | Newest sandbox rules apply |
| Kernel | 4.19.325 | No seccomp user-notify (5.0+), no `openat2` (5.6+). Design must use `SECCOMP_RET_TRAP` |
| ABIs | `arm64-v8a, armeabi-v7a, armeabi`, `CONFIG_COMPAT=y` | 32-bit guests are possible here, including Android 4.4 |
| Page size | 4096 | Old 4K-aligned ELF files load fine |
| Kernel config | `SECCOMP_FILTER=y`, `ANDROID_BINDERFS=y`, `OVERLAY_FS=y`; no `USER_NS`, no `PID_NS` | No rootless namespaces. Root mode can use binderfs but not PID isolation |
| `/dev/ashmem` | present | Still emulate with memfd; newer hosts drop it |
| `/dev/kvm` | absent | A real VM backend is impossible on this phone |
| Phantom process limit | already `2147483647` | Child-process killer is off on this device; other devices need onboarding |
| Root | Magisk 31.1, adb shell granted | Used for `strace`, AVC logs, loop-mounting images |
| Also installed | Termux, Shizuku | Shizuku can apply the phantom-process setting on unrooted devices |

Build machine: Windows 11, 32 threads, 32 GB RAM, 463 GB free, Android SDK with
platform 37 and build-tools 37 at `C:\Program Files (x86)\Android\android-sdk`,
JDK 17. Missing: NDK, Rust, WSL, Docker. AOSP ROM builds need Linux; see section 8.

Other devices differ in two ways that the design must tolerate: many newer
phones are 64-bit only (no 32-bit guests, so no Android 4.4), and some use 16K
pages (4K-aligned guest binaries cannot be mapped directly).

## 3. Core idea

Guest binaries run natively on the host CPU and host kernel. Nothing is
emulated at the instruction level. Three things make an unmodified Android
userspace believe it owns a machine:

1. **A syscall shim in every guest process** rewrites paths into the container
   directory, fakes UIDs and mounts, and redirects device nodes.
2. **Userspace replacements for kernel drivers** the guest expects: binder,
   ashmem, evdev input, the emulator's goldfish pipe.
3. **Host services** that sit behind those fake devices: GPU renderer, audio
   sink, input source, network helpers.

Design rule used throughout: **the trap layer must make unmodified binaries
work; ROM patches are only a speed optimisation that call the same shim entry
points.** This lets development start on stock AOSP emulator images before any
ROM build infrastructure exists, and one runtime serves every guest version.

The virtual hardware deliberately imitates the Android Emulator ("goldfish /
ranchu"). AOSP ships a maintained emulator device tree for every Android
release, so the guest HALs for graphics, sensors and GPS already exist.

## 4. Architecture

```
┌──────────────── Host app (one APK) ─────────────────────────────────────┐
│ UI process (Kotlin, Compose)                                            │
│   VM list · ROM manager · settings · DisplayActivity (SurfaceView)      │
│        │ AIDL (Surface, input events, control)                          │
│ :vm process (foreground service) loads libnbhost.so                     │
│   ┌────────────┬─────────────┬───────────┬──────────┬───────────────┐   │
│   │ supervisor │ binder      │ renderer  │ audio    │ net helpers   │   │
│   │ (Rust)     │ broker(Rust)│ gfxstream │ AAudio   │ dns/netd stub │   │
│   └─────┬──────┴──────┬──────┴─────┬─────┴────┬─────┴───────┬───────┘   │
│         │ unix sockets in the container's private dev directory         │
│ ┌───────┴─────────────┴────────────┴──────────┴─────────────┴────────┐  │
│ │ Guest processes (children of :vm, same UID)                        │  │
│ │  each = nb-loader → nb-shim (seccomp + SIGSYS) → guest linker → ELF│  │
│ │  init → servicemanager, surfaceflinger, zygote → system_server,apps│  │
│ └────────────────────────────────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────────────────────────┘
```

### 4.1 nb-loader (userland exec)

Apps targeting modern SDKs cannot `execve` files from their data directory.
The loader is a small static binary shipped in the APK's native library
directory, where execution is allowed. Every guest `execve` becomes
`execve(loader, [guest_path, argv...])`. The loader is linked at a fixed
address and contains the shim, so the shim sits at the same address in every
guest process (verified on the phone for both ABIs). It maps the guest ELF and its interpreter from the rootfs, builds the
stack and auxv, and jumps. It handles `#!` scripts and both ELF classes
(separate arm64 and arm32 loader builds).

Spike S1 confirmed this on the reference phone: `execve` from app data is
denied at target SDK 29 and above, executable file mappings from app data are
allowed. An anonymous-copy mapping mode is kept as a fallback for hosts that
forbid those mappings and for 16K-page hosts.

### 4.2 nb-shim (syscall layer)

A freestanding `no_std` library linked into the loader binary, so it is present in every guest process.

- Installs one seccomp-BPF filter at container start. It returns
  `SECCOMP_RET_TRAP` for an intercept set of syscalls unless the instruction
  pointer lies inside the shim's fixed address range. The filter is inherited
  by all descendants.
- A `SIGSYS` handler decodes the trapped syscall, handles it, and writes the
  result into the saved registers.
- The filter also matches `ioctl` request numbers, so only ashmem (`0x77`),
  binder (`'b'`) and evdev (`'E'`) ioctls trap. Ordinary `read`/`write` never trap.
- `rt_sigaction` and `rt_sigprocmask` are intercepted so a guest cannot block
  or replace the `SIGSYS` handler.
- Exports a direct-call entry table (address published through an auxv entry)
  so patched guest libraries can skip the trap.

Subsystems inside the shim:

| Subsystem | Behaviour |
|---|---|
| Path translation | Lexical normalisation, binding table (guest prefix → host path), prefix with container root. Reverse translation for `getcwd`, `readlink` of `/proc/self/exe`, `/proc/*/fd/*` |
| Symlinks | Absolute targets are stored as host paths (container root prepended) at `symlink()` time and during rootfs extraction, so the kernel resolves them inside the root. `readlink` strips the prefix again. Moving a container needs a fix-up pass |
| Credentials | Virtual uid, gid, groups and capabilities per process; survive `fork` (memory copy) and `exec` (passed through an inherited memfd) |
| File metadata | A `user.nb` xattr on each file and directory: fake owner, mode, device number. Defaults derived from an `fs_config`-style rule table by path. Real mode bits stay owner-accessible (spike S3) |
| Hard links | App data forbids `link()` (spike S3). Emulated with the PRoot link2symlink scheme: content moves to a hidden store name, every link name is a symlink to it |
| Fake privileged calls | `mount`, `umount`, `chroot`, `setns`, `unshare`, `reboot`, `sethostname`, `mknod`, cgroup and `/proc/sys` writes succeed virtually. `kill(-1)` is confined to container PIDs |
| Devices | Dispatch table from guest `/dev` path to an emulation (section 4.3) |
| W^X handling | `mprotect` that would need `execmod` (old libraries with text relocations) is satisfied by remapping the range as anonymous memory |

PIDs are not virtualised. The few `getpid() == 1` assumptions in init are
handled by the shim returning 1 for the container's init process only.

### 4.3 Virtual devices

| Guest node | Backing |
|---|---|
| `/dev/binder`, `/dev/hwbinder`, `/dev/vndbinder` | Unix socket to the binder broker; `BINDER_WRITE_READ` emulated in the shim |
| `/dev/ashmem` | `memfd_create`; ashmem ioctls mapped to `ftruncate`/`fstat`/no-ops |
| `/dev/qemu_pipe`, `/dev/goldfish_pipe` | Unix stream socket to the host service multiplexer (`opengles`, `qemud:sensors`, `qemud:gps`, ...). After connect the fd is a plain socket, so data I/O is untrapped |
| `/dev/input/event0` | Socket carrying `input_event` structs; `EVIOCG*` answered from a static multitouch description |
| `/dev/__properties__`, `/dev/socket/*` | Ordinary files and sockets in the container's dev directory |
| `/dev/null`, `zero`, `random`, `urandom`, `tty`, `ptmx` | Host nodes |
| `/dev/alarm` (≤5.x), `/dev/log/*` (≤4.4) | timerfd-based and ring-buffer emulations |
| `/dev/kmsg`, `/dev/pmsg0` | Sink into the supervisor's log |
| `/proc`, `/sys` | Host filesystems with an overlay of synthesized files (`/proc/cmdline`, `/proc/mounts`, battery, etc.) |

### 4.4 Binder broker

The largest single component. It reimplements the kernel binder driver's
semantics in the supervisor: per-process handle tables, node and reference
counting, synchronous and one-way transactions, thread pool management
(`BR_SPAWN_LOOPER`), death notifications, context manager registration, file
descriptor passing (`SCM_RIGHTS`), `sender_pid`/`sender_euid` stamping from
virtual credentials. It supports wire protocol 8 (64-bit) and 7 (32-bit) and
three independent contexts (binder, hwbinder, vndbinder).

The broker core is pure logic with no OS dependencies, so it is unit-tested on
the build machine. The shim side translates the `ioctl` buffers to socket
messages and manages the receive buffer that the real driver would `mmap`.

The kernel's `binder.c` is GPL. Implement from the UAPI header and protocol
behaviour, do not copy code.

### 4.5 Graphics

Guest side: AOSP `goldfish-opengl` (the emulator's GLES encoder, gralloc and
hwcomposer). It serialises GL calls into the `opengles` pipe.

Host side: `gfxstream` (successor of emugl's `libOpenglRender`) built with the
NDK in GLES-passthrough mode, decoding the stream onto the phone's GPU and
presenting into the `Surface` passed from the UI process. No framebuffer
copies. Vulkan guests are a later item.

This port is the second-riskiest work item. Spike S6 decides between
gfxstream and the older, smaller emugl tree.

### 4.6 Input, audio, network, storage

- **Input:** host `MotionEvent`/`KeyEvent` → multitouch protocol B events on
  the virtual evdev node. Works with every guest version without patches.
- **Audio:** a small guest HAL `audio.primary.nbox` writes PCM to a unix
  socket; the host plays it with AAudio. Until the custom ROM exists, the
  goldfish audio path or silence is acceptable.
- **Network:** guest sockets are host sockets. The supervisor implements the
  `dnsproxyd` and `fwmarkd` socket protocols and a stub `netd`. A guest-side
  component registers one always-connected network with addresses mirrored
  from the host.
- **Storage:** rootfs is a `tar.zst` extracted into app data. `/sdcard` is a
  container directory; optional bridge to host shared storage.

### 4.7 Host app

Kotlin, Jetpack Compose, single-activity. Two processes: UI and `:vm`
(foreground service, type `specialUse`). Onboarding checks ABI support, page
size, free space and the phantom-process limit, and can fix the last one via
root or Shizuku, or shows the adb command. No network access except
user-initiated ROM download with checksum and signature verification, and
(from 0.7.3) the update check when the app opens, which can be turned off.

## 5. Technology choices

| Area | Choice | Reason |
|---|---|---|
| Host UI | Kotlin 2.x, Jetpack Compose, Gradle Kotlin DSL | Standard, well covered by small models |
| Runtime (supervisor, broker, loader, shim) | Rust stable, `cargo-ndk`; `no_std` for loader and shim | Memory safety in signal-handler and IPC code; broker logic testable off-device |
| Rust crates | `linux-raw-sys`, `zerocopy`, `jni`, `zstd`, `tar`, `sha2`, `minisign-verify` | Small, audited, no async runtime needed |
| Renderer | C++17, gfxstream, NDK CMake | Reuse of the emulator's decoder |
| Renderer on the CPU | SwiftShader's OpenGL ES (2021, LLVM 10 JIT), NDK CMake; added 2026-12-07 (card G15, renderer/README.md) | Android 8 and later need OpenGL ES 2 to draw; phones whose GPU cannot run the renderer, and guests with GPU rendering off, get it from the CPU |
| Guest patches and HALs | C/C++ in AOSP trees, kept as patch series per version | Must match AOSP build system |
| Tooling | Python 3 `tools/nb.py` (build, push, run on-device tests over adb) | Already on the build machine, portable |
| ROM builds | Docker images per Android version on Linux | Old releases need old Ubuntu and JDK |
| CI | GitHub Actions for Rust and APK; self-hosted runner for ROMs | AOSP does not fit hosted runners |
| Licences | Runtime and app GPL-3.0-or-later; guest patches Apache-2.0 | Keeps forks open; guest side must match AOSP. Your call |
| SDK levels | `minSdk 29`, `targetSdk` current (36); see spike S1 | Off-Play, so targetSdk is a technical choice only |

Prior art to read before coding (verify licences before copying anything):
PRoot and Termux's fork (path translation, loader), twoyi (closest open
project, Rust, discontinued), redroid and Waydroid (lists of AOSP changes
needed to run without real hardware), Android Emulator `goldfish-opengl` and
`gfxstream`.

## 6. Roadmap

Each milestone ends with a check that can be run on the phone. Effort is in
focused engineer-weeks for a strong developer and is a rough estimate.

| # | Milestone | Exit check | Weeks |
|---|---|---|---|
| M0 | Foundations and spikes | Repo builds; `nb.py doctor` green; all spike reports written | 2 |
| M1 | Guest shell | `nb.py guest-sh` gives a working `/system/bin/sh` from the Android 7.1 image inside the app sandbox; path test suite passes | 4 |
| M2 | Init and binder | Guest init runs its `.rc` files; `servicemanager` up; guest `service list` prints services | 6 |
| M3 | Headless boot | `sys.boot_completed=1`; guest `pm list packages` and `am start` work | 5 |
| M4 | Pixels and touch | Launcher visible in `DisplayActivity` at ≥30 fps; touch works | 6 |
| M5 | Daily-usable alpha | Audio, network, APK install from host, clean shutdown, complete app UI | 5 |
| M6 | Own ROM | AOSP 7.1.2 `nbox_arm64` build with fast-path patches; signed ROM download. First public release | 5 |
| M7 | More guests | Android 9 (Treble, hwbinder), then 5.1, 4.4 (32-bit), 11–13 | 4–6 each |
| M8 | Polish | Vulkan, camera, sensors, GPS, clipboard, multi-instance, floating window, guest root toggle | ongoing |
| M9 | Root fast mode (optional) | Same guest using a private binderfs instance and real UIDs | 3 |

M1–M5 use the stock AOSP emulator system image for API 25 as the guest. That
image is under the Android SDK licence and must not be redistributed, so
nothing is published until M6. M6 can run in parallel from day one on a Linux
machine.

Dependency order: M0 → M1 → M2 → M3 → M4 → M5. Graphics spike S6 and ROM
track R start during M1. Kotlin app tasks only depend on the AIDL contract.

## 7. Main risks

| Risk | Mitigation |
|---|---|
| Binder broker semantics are subtle (refcounts, death, nested transactions) | Spec first, table-driven tests, record/replay of real traffic captured with root `strace` |
| gfxstream does not build or perform on an Android host | Spike S6 early; fallback is the older emugl tree as used by twoyi |
| Host OEM kills child processes | Onboarding fix via root, Shizuku or adb; documented per vendor |
| Future Android tightens exec or seccomp rules for apps | Loader already supports anonymous-memory mapping; targetSdk is not constrained by Play |
| Apps that issue raw syscalls or detect tampering | Trap layer covers raw syscalls; anti-tamper detection is out of scope |
| 64-bit-only or 16K-page hosts | Detected in onboarding; arm64-only guests; 16K hosts get anonymous-copy mapping (slower, more RAM) |
| Scope | Commercial equivalents took teams years. Expect about nine months of focused work to M6 |

## 8. Setup

Done on the build machine: adb root granted; a user-writable Android SDK
(path in `local.properties`) with platform 36, build-tools, NDK 29
and CMake 3.31; Rust stable with both Android targets; `cargo-ndk`.
`python tools/nb.py doctor` verifies all of it.

Still needed for ROM builds (M6): a Linux environment with Docker and about 200 GB per AOSP tree. WSL2 on this PC works for Android 7.1 and 9 (32 GB RAM is enough); Android 12+ wants 64 GB.

## 9. How work is split for smaller models

- **Contract first.** A strong model or a human writes each spec in
  `docs/specs/` (wire formats, traits, register conventions). Implementers do
  not make cross-component decisions.
- **One card, one crate or module, one test.** Cards are sized at roughly
  100–400 changed lines.
- **Tiers.** `S` = safe for a small model with the spec in context. `M` =
  mid-size model, or small model with review. `L` = strong model or human
  (signal handlers, assembly, broker core, renderer port).
- **Off-device tests wherever possible.** Path logic, BPF generation, the
  broker core, evdev encoding and protocol codecs all run under `cargo test`
  on the build machine. On-device checks go through `tools/nb.py`.
- **Context to give an implementer:** the card, the specs it names, the public
  interface files of its dependencies, and nothing else.
