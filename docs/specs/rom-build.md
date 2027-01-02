# Building the guest ROM

Status: card R1 done 2026-11-26: stock `aosp_arm64-eng` builds in 21
minutes on 32 vCPUs (30 GB of source, 56 GB `out/`, 13 GB ccache). Card R2
done 2026-11-27: `nbox_arm64-userdebug` boots under Nestbox to the launcher
(section 4). Card R3 done 2026-11-27: the build becomes a signed `.nbrom`
that the app imports and boots (section 5). Card R4 done 2026-11-27: libc calls the shim directly instead
of trapping (section 6). Code: `guest/build.sh`, `guest/device/nbox_arm64`,
`guest/mkrootfs.py`, `guest/patches`.

## 1. Build machine

Android 7.1.2 builds on Linux, here Ubuntu 18.04 x86-64:

| Need | Amount |
|---|---|
| Disk | 300 GB (measured: shallow source checkout 30 GB, `out/` 56 GB, ccache 13 GB; room for the `nbox_arm64` build next to it) |
| RAM | 64 GB for 32 parallel jobs; 16 GB is the floor |
| CPU | as many cores as possible; `JOBS` defaults to all |

Any Ubuntu 18.04 machine, VM or container works. The project's builds run
on a rented cloud machine (a RunPod CPU pod: 32 vCPU, 64 GB, 300 GB of local
disk). Its disk is cleared when it stops, so a work period starts with
`setup` and `sync` (about an hour) and the machine is removed afterwards.

Network storage (NFS, SMB) for the tree is a bad idea: the build reads and
stats hundreds of thousands of small files. Block storage (iSCSI, a
loop-mounted image file) is fine.

## 2. Steps

```
sudo guest/build.sh setup     # once per machine: packages, OpenJDK 8, repo, user "build"
guest/build.sh sync           # as "build": AOSP $AOSP_TAG into $AOSP (default /aosp)
guest/build.sh build          # as "build": lunch aosp_arm64-eng, make
```

`setup` makes Ubuntu 18.04 fit for 7.1: the packages AOSP lists for 18.04,
OpenJDK 8 for the Jack compiler, Python 2 for the build scripts and Python
3.8 for `repo`. It also takes `TLSv1` out of OpenJDK's disabled TLS
versions when present, since Jack talks to its server over it. `build` sets
`LC_ALL=C` (7.1's prebuilt flex and bison abort otherwise), ccache (50 GB,
in the tree) and a 6 GB heap for the Jack server.

## 3. What leaves the build machine

Only the built system as a root file system archive (section 5), which is
copied to the PC. The ROM is signed on the PC with `nb.py rom pack`; the
signing key never goes to the build machine (container-layout.md section
3.0).

## 4. The `nbox_arm64` device

Code: `guest/device/nbox_arm64`, which `build.sh build` copies to
`$AOSP/device/nestbox/nbox_arm64`. Target: `nbox_arm64-userdebug`.

The device is the emulator's (`aosp_arm64`, board `generic_arm64`,
goldfish HALs) cut down to what Nestbox runs: Nestbox serves the
emulator's devices itself (the GL and qemud pipe, `/dev/eac`, the
framebuffer), so the emulator's HALs work unchanged.

| | Emulator (`aosp_arm64`) | `nbox_arm64` |
|---|---|---|
| Hardware name | `ranchu` | `ranchu` too: Nestbox boots every ROM with `androidboot.hardware=ranchu`, so init reads this device's `init.ranchu.rc` and `fstab.ranchu` |
| Kernel, boot loader, recovery | none, none, built | none |
| `fstab.ranchu` | `/system`, `/cache`, `/data` on virtio disks, SD card | one tmpfs entry: `mount_all` must mount something before init imports `/system/etc/init` and starts the main services (`nonencrypted`) |
| `init.ranchu.rc` | debugfs, `goldfish-setup` (network script), `qemu-props`, console logcat | pipe links, `mount_all`, the properties of `on boot`, `fingerprintd` |
| Sensors HAL | `sensors.ranchu`, `sensors.goldfish` | Nestbox's own HAL instead (`guest/hal/sensors`, card D5, sensors.md): `sensors.nbox` on 5.1 and 7.1, chosen with `ro.hardware.sensors=nbox`; `sensors.ranchu` on 4.4. The phone's accelerometer, gyroscope and magnetometer |
| `qemud`, `qemu-props` | built | not built |
| Variant | `eng` | `userdebug`, framework compiled ahead of time |
| Launcher | Launcher2 (`core.mk`) | Launcher3, as in the SDK's emulator images, with Nestbox's default icons (section 7) |
| Settings overlay | no lock screen, keyboard with hardware keyboard | the same, plus Nestbox's: no voice or SMS (section 7) |
| Telephony, Bluetooth, NFC | emulated radio (`rild`, the phone app, dialer, messaging), Bluetooth app | none (section 7) |
| Sound | `/dev/eac` HAL at 44100 Hz, built-in policy | Nestbox's own HAL, `audio.primary.nbox` (`device/nbox_arm64/audio`, card R6, chosen by `ro.hardware.audio.primary`), and an `audio_policy.conf` with 48000 Hz out and every common rate in (audio.md section 2.2) |
| libc | traps into the kernel | the Nestbox fast path (section 6) |
| Memory of an app | 48 MB (`tablet-dalvik-heap.mk`) | 96 MB (`phone-xhdpi-1024-dalvik-heap.mk`), also on 5.1 and 9 (on 9 above the `inherit-product` lines: the first value of a property counts, and `generic_arm64` brings the tablet's), as 4.4 had: 48 MB is too little for pictures of a phone's dense screen, and 5.1's home screen ran out of it at its first start (issue 22) |

Still the same as the emulator: the camera HAL (told that the host has no cameras) and
the GPS HAL (the emulator's own: `qemud:gps` is answered with NMEA when a
simulated position is set, gps.md), `adbd` (it would start on
`ro.kernel.qemu=1`; Nestbox hides the binary, as for any ROM), ueventd's
coldboot (it runs under the shim).

Nestbox binds substitutes over some files of the emulator image (an
audio HAL, a gralloc name); it skips a substitute that is not in the
image, since this ROM ships the HALs under the names the guest looks for.

### 4.1 Result

A fresh container boots to Launcher3: surfaceflinger reports the boot
finished 3.5 s after it starts, `sys.boot_completed` is 1. The guest
suites pass on it as on the SDK image: `guest test m4` 17/17, `uitest`
7/7, `installtest` 6/6, `audiotest` 3/3 (the 32-bit audio HAL, paced in
real time), `displaytest` 7/7.

Except **clipboard sharing** (`keytest` 3/5): the SDK image's framework
comes from the emulator branch, whose `ClipboardService` has
`HostClipboardMonitor` (the `clipboard` pipe service). AOSP 7.1.2 does not
(it arrived in 8.0), so the guest's clipboard is not linked to the phone's.
It needs a patch to `frameworks/base` in this ROM (card R7).

What the boot needed in Nestbox itself: running 32-bit programs, which
the 64-bit-only SDK image never had (syscalls.md section 18), and a
`/d/wakeup_sources` with one entry: without it system_server reports a
"terrible failure" about kernel wakelocks before the activity manager is
registered, and dies.

For development the build can also go straight into the development
container, through the phone (it loop-mounts `system.img` as root):

```
scp <pod>:/aosp/out/target/product/nbox_arm64/{system,ramdisk}.img build/nbox/
python tools/nb.py rootfs import build/nbox      # rootfs/rootfs-nbox-25.tar
python tools/nb.py guest setup --rootfs nbox-25  # the development container
```

## 5. ROM package (card R3)

```
guest/build.sh package                          # build machine: out/nestbox/nbox_arm64/
scp <pod>:/aosp/out/nestbox/nbox_arm64/rootfs.{tar.zst,json} build/nbox/
python tools/nb.py rom pack --from-build build/nbox   # PC: signs, build/roms/nbox-7-1-arm64.nbrom
python tools/nb.py rom test build/roms/nbox-7-1-arm64.nbrom   # phone: import and boot through the app
```

`package` (`guest/mkrootfs.py`) writes the root file system archive of
container-layout.md section 3.1 without mounting anything: the ramdisk
(`root/`) with the system partition (`system/`) at `/system`, as a pax
tar, zstd level 19 (317 MB; 12 s on 32 vCPUs). Owners, groups and modes
come from AOSP's `fs_config` host tool (`make fs_config`, which `build`
now includes), the table `system.img` and the ramdisk are made with: the
archive's `/system` matches the loop-mounted `system.img` entry for entry
(apart from ext4's `lost+found`). Every entry has the build's time and
the entries are sorted, so the same build gives the same archive. File
capabilities (fs_config's `capabilities=` column, e.g. surfaceflinger's
`CAP_SYS_NICE`) are not stored: Nestbox emulates capabilities and its
extractor does not read them.

`rootfs.json` carries what the manifest takes from the build: API level,
ABIs (`ro.product.cpu.abilist`: arm64-v8a, armeabi-v7a, armeabi),
fingerprint, build id, type and time. `nb.py rom pack --from-build` uses
the archive unchanged, writes `rom.json` (id `nbox-7-1-arm64`, name
"Android 7.1.2 (Nestbox)", and a `build` object: `version` = the build
time in UTC as `YYYY.MM.DD.HHMM` (the day only before card R8, release.md section 2), fingerprint, id, type, time), signs it with the
project key and bundles the three.

`nb.py rom test` copies the package into the app's files and runs two
instrumented tests: `RomImportTest` imports it through the app's own path
(`VmClient.importRom`, the `:vm` job, `nb-run rom import`) and checks that
it is listed and verified; `VmJobsTest` then makes a virtual phone from
it, boots it until `sys.boot_completed` through `VmService` and deletes
it. Result 2026-11-27: 316 MiB imported in 3.1 s, both tests pass. The
ROM stays installed.

## 6. Fast path in libc (card R4)

`build.sh build` first applies Nestbox's changes to AOSP projects
(`patches`, on a clean copy of the files each time):
`guest/patches/bionic/fastpath.py` adds `__nb_svc` to libc's generated
syscall wrappers for arm64 and arm (`__nb_svc_arm64.S`, `__nb_svc_arm.S`)
and makes 49 (arm64) and 51 (arm) wrappers call it instead of `svc #0` /
`swi #0`. The wrappers are linked into `libc.so`, the dynamic linker and
static programs such as `init`, so all of them take the fast path.

`__nb_svc` gets the number (x8 / r7) and the arguments (x0-x5 / r0-r5).
The first time in a process it looks for the shim's entry table at
`ZONE_BASE + 0x40_0000` with `mincore` (works before libc is set up, and an
unmapped address is an error, not a fault) and checks its magic. With a
table it calls the table's `syscall(nr, &args)`, which runs the shim's
dispatcher on a handler stack as a trap would; without one it makes the
syscall. The result is the raw one, so the wrappers' error handling is
unchanged, and the ROM still runs where there is no Nestbox.

The wrappers: every call Nestbox always traps (`TRAPS_A64`, `TRAPS_A32`:
path, metadata, xattr, id, socket-address and signal calls, `close`),
plus `ioctl` and `mmap`, which the filter traps only for some arguments;
the dispatcher passes the others through. Process control (`execve`,
`clone`, `exit`, `kill`, `prctl`, the `set*id` calls, `capset`,
`unshare`, `brk`, ...) and `socket` keep trapping: their handlers rely on
the filter's choice, or they are rare.

Result, the same ROM with and without the patch, 120 s boots in the
development container (`nb.py guest stats`, the container-wide counters
of address-space.md section 2):

| | traps | through the entry table |
|---|---|---|
| without (R3 build) | 143,465 to 152,829 | 0 |
| with | 1,862 to 2,115 | 170,000 to 270,000 |

98.7% fewer traps; what is left is `prctl`, `execve`, `brk` and the
`set*id` calls. The boot time does not change measurably
(`boot_progress_start` to `enable_screen`: 7.2 to 7.5 s either way), and
20 runs of `ls -lR /system` take 1.97 s instead of 2.03 s: on this phone a
trap costs a few microseconds, small next to the shim's path translation
and metadata work. All guest suites pass as before.

### 6.1 Binder benchmark (before card R5)

AOSP's `binderThroughputTest` (frameworks/native/libs/binder/tests; built
on the build machine with `mmm frameworks/native/libs/binder/tests`, not
part of the ROM) forks workers that register binder services and call each
other with empty transactions. The binaries go to the container's
`/data/nb` (`btt64`, `btt32`, copied in with run-as) and
`tools/guest/binderbench.sh` runs them in a booted guest. 2026-11-27, POCO
F3, software-mode boot, three runs each, transactions per second:

| | R3 ROM (traps) | R4 ROM (fast path) | change |
|---|---|---|---|
| 64-bit, 2 workers | 7,123 / 6,589 / 6,772 | 8,866 / 8,459 / 7,997 | +24% |
| 64-bit, 4 workers | 8,291 / 8,383 / 8,331 | 9,548 / 9,627 / 9,600 | +15% |
| 32-bit, 2 workers | 1,197 / 1,069 / 1,105 | 1,296 / 1,110 / 1,140 | +5% (noise) |

Latency with the fast path, 64-bit: median 0.2 to 0.6 ms, 99th percentile
1 ms; 32-bit: median 1.4 to 1.8 ms, 99th percentile 3.7 to 4.5 ms.

What it means for card R5: libbinder's transactions are `ioctl` calls,
which R4 already sends through the entry table, so the +15 to 24% is
already in; calling the shim from libbinder directly would only skip the
libc wrapper. A transaction still costs about 240 microseconds per worker
(the broker round trip of binder-semantics.md over sockets), several times
a real kernel's, and 32-bit binder is six to seven times slower than
64-bit. Both are runtime work, not ROM work.

**32-bit binder (fixed the same day).** It was not slow, it slowed down:
2,000 iterations ran at 5,719 per second, 40,000 at 471, while 64-bit
stayed at about 8,600. Both ABIs made the same four shim calls per
transaction (`nb.py guest stats` before and after a run). The cause was
in the shim: it told the broker where the receive buffer was mapped as
`base as u64`, and on arm `base` is an `i32`, so an address above 2 GiB
(every 32-bit process maps it at `0xe...`) was sign-extended. The broker
then handed out buffer addresses whose upper half the 32-bit libbinder
drops, its `BC_FREE_BUFFER`s matched no buffer, and every receive buffer
stayed allocated; the first-fit search over them made each transaction
slower than the last, and a long-running 32-bit service (audioserver,
cameraserver, mediaserver) would in the end have run out of buffer space.
With the address zero-extended:

| | before | after |
|---|---|---|
| 32-bit, 2 workers | 1,197 / 1,069 / 1,105 | 7,540 / 7,657 / 7,653 |
| 64-bit, 2 workers (unchanged) | 8,866 / 8,459 / 7,997 | 8,511 / 8,242 / 8,429 |
| 64-bit, 4 workers (unchanged) | 9,548 / 9,627 / 9,600 | 9,494 / 9,436 / 9,647 |

32-bit now runs as fast at 40,000 iterations as at 2,000 (7,377 to 7,488
per second), and its latency is 64-bit's: median 0.2 ms, 99th percentile
1 ms. What is left for R5 is the broker round trip.

### 6.2 The broker round trip (card R5)

Measured in the guest with `binderThroughputTest`, `nb.py guest stats` and,
in a throw-away build, timers around each step of the broker's loop
(2026-11-27, POCO F3, software-mode boot, 64-bit, 2 workers):

| per request (3 per transaction) | microseconds |
|---|---|
| `recvmsg` of the request | 2.2 |
| `process_vm_readv` of the write buffer | 2.0 |
| the driver (`nb-binder`) | 4 to 5 |
| `poll` eventfd bookkeeping | 1.1 |
| `sendmsg` of the answer | **22** |

The broker is busy for about 105 microseconds of every transaction, so at
9,000 transactions per second its one thread is occupied all the time and
four workers get little more than two; yet it uses only 45 to 50% of a CPU.
The time goes into `sendmsg` waking a guest thread that sleeps in
`recvmsg`, not into work: spike S5 (`nb-testbins`, `spike_s5`, run in the
app with `nb.py test spike_s5 --mode app`) shows the same send costing
2.3 microseconds when nobody waits, 25 when it wakes a sleeping thread and
2.8 when the reader spins, and every hop twice as expensive in the app as in
the shell (a direct ping-pong 23.5 against 9.7 microseconds).

Tried, and measured with the benchmark:

| change | 64-bit 2 / 4 workers, 32-bit | result |
|---|---|---|
| none (after the 32-bit fix) | 8,400 / 9,500 / 7,600 | |
| **deferred `BR_TRANSACTION_COMPLETE`** (binder-semantics.md section 5): 3 requests per transaction instead of 4 | **9,790 to 10,030 / 11,620 to 11,900 / 9,170 to 9,350** | **+18% / +24% / +22%, kept** |
| broker spins up to 20, 50, 100 microseconds before blocking | no change | dropped |
| guest spins (30, 100 non-blocking receives) before blocking | 5,460 and 3,540 (2 workers) | much worse: the spinning takes the broker's CPU; dropped |
| broker thread at nice -10 | 5,780 | worse; dropped |
| answer woken threads before the caller | no change | dropped |
| wake the guest through an eventfd instead of the socket (spike) | ten times slower round trip | not tried in the broker |

Latency after the change: median 0.2 ms, 99th percentile 0.6 to 1 ms,
32-bit as 64-bit. What remains is the cost of a wake-up on this kernel in an
app's cgroup, paid once per request. Going below it means fewer requests or
fewer threads in between, for example a driver in shared memory that guest
threads run themselves, with the broker only for what needs a third party.
That is a design change, not a card of M6.

## 7. Guest additions (card R7)

What makes the ROM Nestbox's own rather than the emulator's (2026-11-27):

| | How | Where |
|---|---|---|
| Host clipboard | Android 8.0's `HostClipboardMonitor` patched into 7.1.2's `ClipboardService` (clipboard-keyboard.md section 2); a copy goes to the host only once the app's write was allowed | `guest/patches/frameworks_base/clipboard.py` |
| Network agent | NestboxNet (W3) built from `guest-net/` as a privileged platform app; `ro.nestbox.guest_net=rom` tells the host app not to copy its own in (network.md section 6) | `guest-net/Android.mk`, copied to `packages/apps/NestboxNet` by `build.sh` |
| No telephony | `aosp_base.mk` instead of `aosp_base_telephony.mk` (no dialer, messaging, cell broadcast, carrier config, `rild`); NestboxNet's `LOCAL_OVERRIDES_PACKAGES` takes out what `core.mk` still brings: TeleService (`com.android.phone`) and WAP push. `config_voice_capable` and `config_sms_capable` false, like a Wi-Fi tablet. The framework's telephony classes, Telecom and the telephony provider stay, for apps that ask | `nbox_arm64.mk`, `overlay/frameworks/base` |
| No Bluetooth, NFC | Bluetooth and its MIDI service overridden as above (the service never started: `ro.kernel.qemu` makes system_server skip it); NFC was never built | `guest-net/Android.mk` |
| Hardware features | `nbox_core_hardware.xml` instead of `handheld_core_hardware.xml`, which claims a camera, compass, accelerometer, network location and Bluetooth that Nestbox does not have; the 4.4 ROM claims the accelerometer, gyroscope and compass, which it has (sensors.md) | `nbox_core_hardware.xml` |
| Home screen | Launcher3's default layout: Browser, Gallery, all apps, Downloads, Settings in the hotseat; Calculator, Calendar, Clock, Music on the first page. No Phone or Messaging, no Camera | `overlay/packages/apps/Launcher3` |
| Root for apps | `su` lets any user in when `ro.boot.nestbox.su` is 1 and is 06755 (fs_config); the shim applies the set-user-ID bit on exec (syscalls.md section 5). nb-run's `--su` (the virtual phone's **Root access for apps** setting, settings-logs.md) puts `androidboot.nestbox.su=1` on the kernel command line; without it nb-run hides `/system/xbin/su`, so apps that look for root do not find it. Root in the guest gives nothing on the phone | `guest/patches/system/su.py`, `nb-run` |
| Boot animation | a nest box that fades in over three pulsing dots, 256x256 at 20 fps, drawn by a script at build time (no image files in the repository) | `bootanimation/make.py` |
| Music starts (from 0.6.3) | its service opened its preferences for every app, which Android 7 refuses | `guest/patches/packages_apps_Music/prefs7.py` |
| Values old apps expect (4.4, 5.1, 7.1) | there is no phone app, so `TelephonyManager` answered null, which crashed old games. An app with READ_PHONE_STATE now gets a made-up device ID, `01` as its software version and an empty phone number | `guest/patches/frameworks_base/deviceid.py` |
| Frame times (4.4, 5.1, 7.1; ROMs from 0.7.0) | surfaceflinger's 60 Hz ticks follow the phone's display (display-input.md section 8.1) | `guest/patches/frameworks_native/vsync.py`, `TARGET_RUNNING_WITHOUT_SYNC_FRAMEWORK` in `BoardConfig.mk` |
| Frame times (9; ROMs built since 2026-12-30) | the same for the emulator's composer, which makes the ticks there | `guest/patches/device_goldfish/hwcvsync.py`, the same flag |
| Frame times (11, 12, 13; ROMs built since 2026-12-30) | the same for the newer composer; surfaceflinger keeps listening to it while apps ask for frames | `guest/patches/device_goldfish/hwcvsync.py`, `guest/patches/frameworks_native/keeplistening.py` |
| Model name | `Nestbox phone`: old native games copy the model into 20 bytes, and the earlier `Nestbox virtual phone` overran them | `PRODUCT_MODEL` in the device's `.mk` |

Settings' Bluetooth screens crashed without an adapter on Android 5.1, 7.1,
9, 12 and 13; `guest/patches/packages_apps_Settings/bluetooth.py` makes them
check for one (from 0.6.3; 11 does so itself).

Two faults of Android's sound code that hung games, patched in every ROM
(`sound` in `build.sh`; 2026-12-27, from the next ROM builds):

- `guest/patches/frameworks_wilhelm/headatend.py`: OpenSL ES called an app's
  end-of-sound callback while it held the player's lock; an app that used
  the player there, or from another thread that the callback waited for,
  hung (AOSP 4.1 to 13).
- `guest/patches/frameworks_av/writers.py`: with two threads writing to one
  `AudioTrack`, the only wake-up could go to the other one, and a thread
  waited for ever for room in an empty buffer. It now looks again twice a
  second.

H.264 video on Android 4.4 and 5.1 (`avc_decoder` in `build.sh`; 2026-12-28,
from the next ROM builds): their software decoder knows only the Baseline
profile, phones of the time decoded the rest in hardware, so Main and High
profile video did not play at all. `guest/patches/frameworks_av/avcdec.py`
builds libavc, the decoder Android has used since 6.0 (7.1.2's source,
fetched at build time and checked by commit), with Android 6's component for
it, as `OMX.google.h264.decoder`. On 4.4 it also fixes the list of profiles a
decoder names, which was always empty. Checked on 4.4 on the F3, processor's
own 32-bit mode and translated: six clips (Baseline, Main, High, 426x238,
interlaced, 720p High; 120 frames each) decode to exactly ffmpeg's pictures,
720p at about 170 and 87 frames per second; before, only the Baseline clip
did. `MediaPlayer` shows the picture; `e4` 24/27, the three being the checks
that need the network (Wi-Fi was off). On 5.1, 2026-12-28, the same six clips
are exact in both modes too (720p about 195 and 95 frames per second); `e5`
23/25, the two being network checks.

Result: 1,660 files instead of 1,689, the package 293 MiB instead of
317 MiB. `nb.py guest boottime` (cold boot through the app, start to
`sys.boot_completed` as `VmService` sees it, which polls every 2 s):
8.5 s in three of three runs (before R7: 8.5 and 10.6 s), 6.3 and 10.6 s for the
first boot of two new containers; the SDK image 10.6 s. The card asked for
under 25 s. `guest additionstest` checks the table above (7/7, or 8/8 with
root for apps); every other suite passes on the ROM, `keytest` now 5/5.

## 8. Android 9: `nbox9_arm64` (card E9)

Built on 2026-11-29 on a RunPod CPU pod (32 vCPU, 64 GB, 300 GB):
`AOSP_TAG=android-9.0.0_r61 guest/build.sh sync` (45 GB, under an hour),
then `guest/build.sh build nbox9_arm64-userdebug` and
`guest/build.sh package nbox9_arm64`. The same Ubuntu 18.04 setup serves
both versions; Android 9 brings its own JDK and has no Jack.

Stock first (R1's step): `build.sh build aosp_arm64-userdebug` (22 min)
and `package generic_arm64` boot under Nestbox with Android 9's profile
(`guest setup --rootfs aosp-28` after `rootfs import`). Its keystore aborts
in a loop: the StrongBox test keymaster (`keymaster@4.0-strongbox-service`)
also answers as keymaster 4.0 "default", which the device manifest does
not list.

The device (`guest/device/nbox9_arm64`, copied alone into
`device/nestbox` by `build.sh`, as each Nestbox device is for one
version):

| | `aosp_arm64` (Android 9) | `nbox9_arm64` |
|---|---|---|
| Board | `generic_arm64`: system-as-root, vendor partition, goldfish HALs | the same (included), with room: system 2 GiB, vendor 200 MiB |
| Product | `emulator.mk` with `aosp_base_telephony` | `emulator.mk`'s list without StrongBox, SwiftShader (Android 9 builds it for x86 and 32-bit ARM only) and CarrierConfig; `aosp_base` |
| Sound | goldfish ALSA HAL | Nestbox's HAL (`audio/`, the 7.1 source as a vendor module, `ro.hardware.audio.primary=nbox` in the vendor build.prop, which the goldfish rc's `setprop` does not replace) |
| Features | goldfish `handheld_core_hardware.xml`, camera, fingerprint, Wi-Fi | `nbox_core_hardware.xml`, Ethernet, and Wi-Fi: without that feature system_server starts no Wi-Fi service and Android 9's SystemUI crashes on the missing `WifiManager` |
| Additions (section 7) | none | NestboxNet (now with `LOCAL_PRIVATE_PLATFORM_APIS`, which Android 9 asks for, and NFC overridden as well), the boot animation, the Launcher3 and framework overlays (Android 9's Launcher3QuickStep is built from the same directory) |
| Patches | none | the fast path (`fastpath.py` applies unchanged: Android 9 still keeps the generated syscall stubs in the tree; 99.1% of shim calls without a trap) and `su` (`su.py` takes the C++ files, `su.cpp` and `fs_config.cpp`). `deadcontext.py` (2026-12-31): a GL context destroyed while it is current was never destroyed on the host, about 21 MB for each app start. The clipboard patch is not needed: Android 9 has `HostClipboardMonitor` |

`build.sh` changes: Nestbox's additions apply only to `nbox_*` targets
(stock `aosp_*` targets build as they are); ccache only where the tree has
it; `INSTALLCLEAN=1` runs `make installclean` first, which a change of the
product's packages needs (the first `nbox9` builds still carried
TeleService, Bluetooth and NFC from before NestboxNet overrode them).
`mkrootfs.py` adds the vendor partition at `/vendor` where the build has
one. `nb.py`: `guest setup --rootfs nbox-28` takes Android 9's profile
from the name's API level, and `rom pack --from-build` names the package
after the version (`nbox-9-arm64`, "Android 9 (Nestbox)").

Result: 2,895 files, the package 362 MiB. On a fresh container it boots
in about 33 s (GPU mode). `guest test e9` 27/27, `m5` 10/10,
`additionstest` 7/7, `installtest` 6/6, `audiotest` 11/11; `nb.py rom
test build/roms/nbox-9-arm64.nbrom` imports it through the app
(`RomImportTest`) and makes, boots and deletes a phone from it
(`VmJobsTest`). The audio HAL service is 32-bit in this build; it found a
runtime bug: the shim rounded the
control message of a descriptor transfer to its 12-byte header on arm32,
and a 32-bit process's kernel then reads the padding as a second, empty
header and refuses the call, so a binder call carrying three or more
descriptors from a 32-bit process failed. Software rendering stays
unavailable (no GLES 2 software renderer for arm64 in Android 9).

The screen check on the phone (2026-11-29) found three things, fixed in
the next build:

- The hotseat's middle slot was empty: 7.1's overlay keeps it for the
  all-apps button, which Android 9's Launcher3 does not have. It is
  Contacts now. (The first slot's browser is Android 9's Browser2, which
  is the WebView shell.)
- The camera provider restarted every 5 s: the goldfish camera HALs build
  only for the stock emulator devices (`TARGET_DEVICE` filter), so the
  provider had no module, while cameraserver waited for the instance the
  vendor manifest declares. The device drops the camera packages and has
  its own `manifest.xml` (goldfish's without the camera provider).
- The battery showed "!": the guest had none. That is fixed in the
  runtime for every ROM (container-layout.md section 2.3).

`e9` now has 31 checks, among them that no service restarts. Google's
image has the same DHCP client loop (`dhcpclient_def` on the emulator's
`eth0`); nb-run hides `/vendor/bin/init.ranchu-net.sh`, which starts it.

## 9. Android 5.1: `nbox5_arm64` (card E5)

Built on 2026-11-30 on a new RunPod CPU pod (32 vCPU, 64 GB, 300 GB):
`AOSP_TAG=android-5.1.1_r38 guest/build.sh sync` (19 GB, minutes), then
`guest/build.sh build nbox5_arm64-userdebug` (39 min from scratch, 24 min
after an overlay change) and `guest/build.sh package nbox5_arm64`.

Android 5.1 on the same Ubuntu 18.04 setup needed:

- **Java 7.** Ubuntu 18.04 does not package it: `setup` installs Azul's
  OpenJDK 7 build (Zulu 7) in `/opt/jdk7`, and `build` puts it first in
  `PATH` for trees whose `.nestbox-tag` is `android-5.*`. 5.1's version
  check wants `java version "1.7`, which current OpenJDK 7 builds print as
  `openjdk version`: `guest/patches/build_core/java7.py` accepts both.
- **The host assembler.** 5.1's host clang runs with `-no-integrated-as`
  and so used Ubuntu's binutils 2.30, whose relaxed GOT relocations the
  tree's 2011 prebuilt linker rejects ("unsupported reloc 43").
  `guest/patches/build_core/host_as.py` points clang at the prebuilt
  toolchain's own assembler (`-B`), as its linker flags already did.
- **gperf** (5.1's WebView), now in `setup`'s packages.
- (The patches folder is `build_core`, not `build`: the source archive for
  the pod excludes every `build` directory.)

A stock `aosp_arm64-eng` build got past both build errors and was then
stopped: Google's 5.1 image already serves as the stock reference.

The device (`guest/device/nbox5_arm64`):

| | `aosp_arm64` (Android 5.1) | `nbox5_arm64` |
|---|---|---|
| Board | `generic_arm64` (no vendor partition, no `*.ranchu` HALs in 5.1's tree) | the same (included), system 1.5 GiB, `TARGET_BOARD_PLATFORM := goldfish`: libhardware tries `ro.board.platform` after `ro.hardware` (ranchu, Nestbox's name for every ROM), so the goldfish HALs load |
| Product | `emulator.mk` with `aosp_base_telephony` | `aosp_base`; the GL libraries, `gralloc.goldfish` and `gralloc.default` (gralloc.goldfish loads it itself without a GPU), lights, GPS, power, vibrator; no sensors, camera, qemud or setup script |
| Storage | an SD card through vold and FUSE | the same paths (`/storage/sdcard`, `/mnt/media_rw/sdcard`, `EXTERNAL_STORAGE`) in the device's own `init.ranchu.rc`, without the FUSE daemon: Nestbox's vold stand-in reports the card mounted and binds the container's storage at both (container-layout.md section 2.5) |
| Sound | goldfish `/dev/eac` HAL | Nestbox's HAL (the 7.1 source, built with `-std=gnu99` and without `get_capture_position`, which 5.1's HAL interface lacks) |
| Additions (section 7) | none | NestboxNet (the build drops `android:directBootAware` from its manifest for 5.x trees: 5.1's aapt does not know it), the boot animation, the framework overlay, and a Launcher2 overlay (`default_workspace.xml`): 5.1's home screen is Launcher2, as in the SDK image, with Nestbox's hotseat (Browser, Gallery, all apps, Downloads, Settings) |
| Patches | none | all three of 7.1's (`patches5` in `build.sh`): the fast path (`fastpath.py` finds six wrappers under 5.1's names, `close.S` for 7.1's `___close.S`, and `statfs64` for `__statfs` on arm64; 97.5% of shim calls without a trap), `su` (`su.py` takes 5.1's `myuid` check and its mode table in `include/private/android_filesystem_config.h`), the host clipboard link (applies unchanged) |
| Settings | `generic` overlays | a SettingsProvider overlay: no lock screen, and the screen stays on while plugged in (what the emulator overlays give 7.1 and 9; the guest's lock screen took the keyboard's input) |

`build.sh` deletes `system/build.prop` before each build: 5.1 kept the
first build's, so later packages had the same version and the app refused
them ("already installed, and the package's build is not later").

`mkrootfs.py`: 5.1's `fs_config` has no `-D` (the product's own config
files came with Android 7.0; the table is compiled in), so it is called
without it below API 24. `nb.py rom pack --from-build build/nbox5` names
the package `nbox-5-1-arm64`, "Android 5.1.1 (Nestbox)"; `guest setup
--rootfs nbox-22` takes API 22's profile.

Result: 1,351 files, the package 231 MiB, arm64 with arm32 as second ABI
(both zygotes run; Google's 5.1 image is 64-bit only). `guest test e5`
20/20 in GPU and software mode, `additionstest` 7/7 (it reads Launcher2's
favourites when Launcher3 has none), `installtest` 6/6, `audiotest` 13/13
with the test tone (heard at 999 Hz at 48 kHz mono and 16 kHz stereo),
`keytest` 5/5, `additionstest` 8/8 after a `--su` boot (an app's uid
becomes root);
`nb.py rom test build/roms/nbox-5-1-arm64.nbrom` passes (`RomImportTest`,
`VmJobsTest`).

## 10. Android 4.4: `nbox4_arm` (card E4)

Built on 2026-12-01 on a RunPod GPU pod (no CPU pod had capacity; the GPU
is unused): `AOSP_TAG=android-4.4.4_r2 guest/build.sh sync` (12 GB), then
`guest/build.sh build nbox4_arm-userdebug` and `guest/build.sh package
nbox4_arm` (about 5 min for a change in the device or a patch).

KitKat on the Ubuntu 18.04 setup needed:

- **Java 6.** `setup` installs Azul's OpenJDK 6 build (Zulu 6) in
  `/opt/jdk6`; `build` puts it first for `android-4.*` trees. KitKat
  refuses any OpenJDK: `java7.py <build> 6` accepts the version and lifts
  that check.
- **GNU make.** KitKat wants 3.81 or 3.82, and a 3.82 built on the pod
  crashed. Ubuntu's make 4.1 builds the tree; `make4.py` turns the
  version check into a warning.

The device (`guest/device/nbox4_arm`) follows `nbox5_arm64`, as an armv7
build for several CPUs (`TARGET_CPU_SMP := true`, cortex-a15): Google's
4.4 image has no memory barriers and needs the `uniprocessor` profile;
this one runs on every core (profile `nbox-19`: goldfish, `ro.hardware`
ranchu). What differs from 5.1:

| | `nbox4_arm` |
|---|---|
| Network | 4.4 has no `NetworkAgent`, so no NestboxNet. The framework overlay lists Ethernet (`networkAttributes`, `radioAttributes`, `config_ethernet_iface_regex`), `ethernet44.py` makes `EthernetDataTracker` give `eth0` Nestbox's configuration without DHCP (10.0.2.15/24, gateway 10.0.2.2, DNS 10.0.2.3), and the supervisor's netd lists `eth0` for API < 21 (`Compat.legacy_ethernet`). Apps see the network as Wi-Fi: the overlay lists Wi-Fi (`"wifi,1,1,..."`: a default network's type must equal its radio), `connectivity44.py` makes the Ethernet tracker for the Wi-Fi radio (WifiService stays, reporting Wi-Fi off), and `ethernet44.py` gives its `NetworkInfo` type `TYPE_WIFI` and the extra information `"Nestbox"` (an SSID). Apps of 4.4's time expect Wi-Fi and some use `getNetworkInfo(TYPE_WIFI)` without a null check (Where's My Water). `connectivity44.py` makes `getNetworkInfo()` answer "not connected" instead of null for Wi-Fi or mobile without a tracker; `isNetworkSupported()` and `getAllNetworkInfo()` are unchanged. |
| Sound | Nestbox's HAL (5.1's source: `popcount` for the channel helpers, 4.4's open signatures, no `get_presentation_position`, its own `dprintf`). 4.4 finds a HAL by `ro.hardware`, board or platform only (`ro.hardware.audio.primary` came with 5.0), so the module is `audio.primary.ranchu`; it fell back to AOSP's stub before. 4.4's policy asks for a 44.1 kHz output and does not ask again: the HAL opens Nestbox's 48 kHz stereo instead. |
| GL | the AOSP 4.4.4 goldfish libraries, older than those in Google's image. `ro.zygote.disable_gl_preload=1`: zygote's GL preload loaded `libEGL_emulation`, which opened a renderer connection on zygote's main thread and kept it in that thread's TLS. Every app inherited it, so all apps' UI threads shared one connection, their commands and replies mixed: `EGL_BAD_ALLOC`, `EGL_BAD_CONTEXT`, failing shaders and Launcher crashes in about half the GPU boots. Google's image gets the same property from its profile. `pipestream44.py` also fixes `QemuPipeStream::readFully`, which asked each `read` for the whole length instead of the rest: harmless on the emulator, where a reply arrives in one piece, but not on a socket. `threadinfo44.py` clears `TLS_SLOT_OPENGL` when a thread's GL state is freed at its exit: libEGL's own exit handler runs later, releases a context still current through `eglMakeCurrent`, and called through the freed connection (Gallery crashed every time it was left: SIGSEGV in `eglMakeCurrent` from `eglReleaseThread`). `bufferdata44.py`: GLES 1's generated encoder copied `size` bytes from `glBufferData`'s `data` even when it is NULL (which reserves a buffer without filling it); like GLES 2's encoder and later releases, it now sends a length of 0, which the renderer's decoder passes on as NULL (Where's My Water crashed in `memcpy` on Play). `gralloc44.py` (2026-12-14): SurfaceFlinger takes screenshots (Recents thumbnails, `screencap`) into a buffer the GPU draws and the CPU reads (`SW_READ_OFTEN | SW_WRITE_OFTEN | HW_RENDER | HW_TEXTURE`); 4.4's gralloc refused it ("Mismatched usage flags"), and its `gralloc_lock` never copied the renderer's pixels to guest memory. Like 5.1's gralloc ("screen capture mode"), it now allows the buffer and reads the color buffer back when a buffer allocated with `HW_RENDER` is locked for reading. The buffer also has to survive being handed over: SurfaceFlinger allocates for a consumer in another process (the screenshot's, an app's `SurfaceTexture`) and drops its own reference once the receiver registered it, but the receiver's `rcOpenColorBuffer` has no reply and stayed in its stream while SurfaceFlinger's close reached the renderer first ("openColorBuffer cb handle ... not found", then `glCheckFramebufferStatusOES error 36055`). Register now follows the open with a call that waits for the renderer's reply, as 5.1's `rcOpenColorBuffer2` does. Checked on the F3 (GPU): `screencap` in the guest shows the screen, Recents has thumbnails, `guest test e4 --gpu` 22/22. Built into the 4.4 ROM and tested on 2026-12-24 (`guest test e4 --boot --gpu` 22/22; 5.1 and 7.1 on 2026-12-25): `swapnull.py` (also 5.1 and 7.1): `eglSwapBuffers` after the window went away queued a NULL buffer and crashed the app in libgui; it now returns an error, as Android 9's library does. `arrays44.py`: a vertex array that is enabled but never described crashed the app in the encoder (memory not cleared); it is left out. `indirect44.py` (`frameworks/base`): games made for Android 1.5 and older pass ordinary Java buffers to `glVertexPointer`; 4.4 means to allow that but drops the call, so they draw nothing. `encoders.py` (also 5.1 and 7.1; 4.4 built and tested on 2026-12-24, 5.1 and 7.1 on 2026-12-25: `e5` 23/25 and `m4` 22/22, the two being checks that need the internet; self-test passes on both): `glDrawArrays` with a negative count, which a driver refuses, made the encoder copy vertices until the app crashed; and a deleted buffer stayed bound in the encoder's state. Built and tested on 4.4 on 2026-12-25 (`e4` 26/27, the name lookup without a network; self-test 15/15; 5.1 and 7.1 the same day): `encoders.py` also leaves out `glDrawElements` with neither an index buffer nor a pointer, which made it read address 0. And `glDrawElements` with a count of 0 (2026-12-25): with no index to look at, lowest and highest stayed -1 and the encoder copied the vertex before the first, a crash when a large array starts at a mapping's edge (`gametest.py selftest`, modes `gl1empty` and `gl2empty`). |
| Packages | 4.4's `generic_no_telephony.mk` itself lists TeleService and Bluetooth, `full_base.mk` lists WAPPushManager, and 4.4's build cannot drop inherited packages. The device has its own copies of that chain without them (`nbox4_base.mk` for `full_base.mk`, which `aosp_base.mk` only inherits, and `nbox4_no_telephony.mk`). TelephonyProvider stays (from `core.mk`). Without TeleService, Settings' **Status** screen crashed: it asked for the phone object before checking for Wi-Fi only, and it runs in the process `com.android.phone`, which is then TelephonyProvider's (radio uid, without the permissions TeleService gave it). `status44.py` asks only where there is mobile data and runs it in Settings' process. 26 Settings screens open without a crash. `deviceid.py` (also 5.1 and 7.1; built and tested on 4.4 only, 2026-12-25): `getDeviceId()` was null without a phone, and many old games crash on that at their start (`new String(null)`). An app with `READ_PHONE_STATE` gets a number made from the container's `ANDROID_ID`: 15 digits with a check digit, starting with 00, the prefix of test numbers, so never a real phone's. |
| Patches | all three of 7.1's in their 4.4 forms (`patches4` in `build.sh`). The fast path: arm only; 4.4's libc still makes the old path calls (`open`, `stat`, `access`, `mkdir`...), so `fastpath.py` takes its own list for 4.4, and it also routes `sigprocmask` and `mprotect`, which only 4.4 traps (the old 32-bit signal set; Dalvik's JIT making code executable); they were 80% of the remaining traps. The helper is built with 4.4's asm macros (no CFI: 4.4's `ENTRY` opens an ARM EHABI frame) and is listed in `syscalls.mk`; the linker takes it too (as `__dl___nb_svc`). 96.8% of shim calls without a trap. `su`: the uid check (5.1's form); 4.4's mode table has su at 06755 already. The host clipboard link: the service is in `services/java` in 4.4, and its `setPrimaryClip` does all the work itself, so `clipboard.py` splits the part after the checks out as `setPrimaryClipInternal`, as later versions have it. |

`mkrootfs.py` reads the ABI from `ro.product.cpu.abi`/`abi2` (4.4 has no
`abilist`). `nb.py rom pack` names the package by ABI (`-arm`).

Result: 1,100 files, 154 MiB. `guest test e4` 22/22 in software mode
and in 20 of 20 GPU boots after the GL fix (one more boot had a
ContactsProvider crash on the first boot after an import, a race in AOSP's
`PhotoStore`), `installtest` 6/6, `audiotest` 11/11 (the tone at
439 Hz on the phone), `additionstest` 5/6 (the packages above).
With the ported patches: `e4` 22/22 in 6 of 7 GPU boots (the first boot
after the import had another ContactsProvider first-boot crash, a
duplicate MIME type row), `installtest` 6/6, `audiotest` 13/13,
`keytest` 5/5 (4.4's TextView puts a space before a paste that would join
a word; the test expects it), `additionstest` 6/7 after a `--su` boot
(an app's uid becomes root) and 5/6 without (su hidden).
Without the telephony packages: `additionstest` 6/6, `e4` 22/22 on
the later boots (the first boot after each import had the ContactsProvider
crash), `installtest`, `keytest` and `audiotest` pass. Package
`nbox-4-4-arm` (150 MiB, signed) passes `rom test`; the app's importer
accepts 32-bit arm ROMs since this card.

## 11. Android 11, 12 and 13: `nbox11_arm64`, `nbox12_arm64`, `nbox13_arm64`

Built on 2026-12-11 on one RunPod CPU pod (32 vCPU, 64 GB, 320 GB), one
tree at a time: `android-11.0.0_r48` (71 GB synced), `android-12.0.0_r34`
(88 GB; API 31, the level of Google's Android 12 image Nestbox boots) and
`android-13.0.0_r84` (101 GB). A first build takes 30 to 90 minutes.

The devices are AOSP's emulator phone, `sdk_phone_arm64`: the product
Google's emulator images are built from, which Nestbox boots with the
profiles of card E11. Each product inherits what `sdk_phone_arm64.mk`
inherits, without the SDK's add-ons and smoke tests, under Nestbox's name,
with its boot animation (in `/product/media`, where Android 10 and later
look first). The board includes `emulator_arm64`'s. What differs from
Google's images and from the older devices:

| | |
|---|---|
| APEX | built flattened (`OVERRIDE_TARGET_FLATTEN_APEX=true` in `build.sh`, supported up to Android 13): the sandbox has no loop devices for apexd. `mkrootfs.py` moves each module from `/system/apex/<module>` to `/apex/<name>` (the name from `apex_manifest.pb`) and leaves only the manifest in `/system/apex/<name>`: the layout `nb.py rootfs fetch` makes from Google's images |
| Partitions | `mkrootfs.py` also packs `product`, `system_ext` and `odm` where the build has them, each at its own directory in the root |
| 32-bit side | 11 has one (12's and 13's emulator boards are 64-bit only). Built for ARMv7-A with NEON (`TARGET_2ND_ARCH_VARIANT`), as the older ROMs: an `armv8-a` build's linker uses Thumb `LDAB`, which Dynarmic does not translate (nb-a32 on 64-bit-only phones) |
| configstore | 11 only: the emulator's vendor manifest lists the SurfaceFlinger configstore HAL, which `base_vendor.mk` builds only for products shipping with API 29 or lower. The device adds the service; without it surfaceflinger waited for it forever |
| Patches | `patches10`: the fast path in bionic's syscall stub generator (`fastpath.py` patches `libc/tools/gensyscalls.py` where the tree has no stub files: the listed stubs call `__nb_svc`, which the generator also emits; two of the wrappers have two underscores now, `__close`...) and `su` (`su.py`, unchanged). No network app in the ROM: the app installs its own, as for Google's images |
| GPS | 12 only: the emulator's `vendor.mk` of that version takes AOSP's example service, which reports a fixed position. The device sets `EMULATOR_VENDOR_NO_GNSS` and adds `android.hardware.gnss@2.0-service.ranchu`, which 11 and 13 have and which reads `qemud:gps` (gps.md, issue 24) |
| Checks | `WITHOUT_CHECK_API=true`: Android 11's test API lint failed on the unchanged tree, and Nestbox changes no API |

`build.sh` changes for these trees: `make` runs without `set -u`
(Android 13's `envsetup.sh` reads unset variables), and each build gets a
fresh time also from Android 10 on, which copies `build.prop` from an
intermediate file that is otherwise not made again
(`obj/ETC/*_build_prop_intermediates`). `mkrootfs.py` reads
`ro.system.build.fingerprint` where `ro.build.fingerprint` is gone.

Runtime fixes found by these builds: the shim's `rt_sigprocmask` through
the fast path read the signal set's size from the wrong argument, so
SIGSYS stayed blocked; Android 11's `pthread_create` blocks every signal
around `clone`, and a new thread's first trapped call killed init (exit
159). nb-a32 now reports `AT_HWCAP2` (AES, SHA2, CRC32; with 0, BoringSSL
read the 64-bit CPU's `/proc/cpuinfo`), and Dynarmic patch 0008
transfers a Thumb `LDM`/`STM` with one register (`pop.w {lr}` in
Android 11's `boot.oat`).

Results on the Poco F3: `nb.py rom test` imports each package through
the app and makes, boots and deletes a phone from it. `guest test m4`
gives 11 of 17 on both Nestbox's ROMs and Google's images of the same
versions, failing the same checks (7.1's storage and input layout
expectations); `m5` gave 7 of 10 on Android 11 for both (no default
network; 10 of 10 since 2026-12-15, network.md section 6). The 11 ROM also boots translated (nb-a32 for its 32-bit
side, `--translate32`) in about 40 s, `m4` 11 of 17.
Android 13's ROM gives `m4` 10 of 17: one check more than Google's
image fails, "its keys use the generic layout" (as both Android 11
images do; open).

Since 2026-12-25 the emulated storage works on all three (syscalls.md
section 16.2; the missing OMX service of 12 and 13: container-layout.md
section 2.2), and `m4` checks the same facts in the newer versions'
output: 22 of 22 on 11, 12 and 13, `installtest` 6 of 6, `keytest` 5 of
5. Settings,
SystemUI and the launcher no longer crash on 11: the renderer reported
more vertex arrays than the guest's library has room for
(renderer/README.md, `GLESv2Decoder`).

Video plays on 11, 12 and 13 since the same day (H.264, HEVC, VP9 and
MPEG-4, in the gallery's player). Their graphics mapper keeps a video
buffer as planar YUV in the guest's memory and hands it to the host by
address, which the renderer cannot read. `nb-run` therefore patches the
guest's renderControl encoder (`PATCHES` in `nb-run.rs`, one entry per build
of the library; it replaces the patch of the mapper): the pixels go through
the pipe, and two calls that would only wait for the host return at once.
The renderer converts them (renderer/README.md, `ColorBuffer`). A ROM whose
library is another build is not patched, and `nb-run` says so. On the F3
H.264 shows 30 fps in 720p and 1080p on all three. On 12 and 13, whose codec
service decodes and hands over frames on one thread, 1080p takes about 30 ms
of the 33 a frame has, and only when the guest was started from Nestbox's
screen (host-ipc.md section 2). Android 12's MPEG-4 decoder
refuses 640x480 itself.

`screenrecord` works on all three. On 11 it recorded but did not return,
since the broadcast it sends at the end waited for all those before it, and
`BOOT_COMPLETED` waited for com.android.phone, which was stuck in its
`onCreate`: no app got a background broadcast for minutes after a boot. The
ROM's radio daemon reads `rild.libpath`, the ROM sets
`vendor.rild.libpath`, and without a library it registered no `IRadio`.
`nb-run` sets both (`write_vendor_build_prop`).

## 12. Android 14: `nbox14_arm64`

Built on 2027-01-01 (about an hour on 32 processors, 489 MB) from
`android-security-14.0.0_r32`, the newest tag of the line Google's tested
image comes from (`UE1A`); the quarterly releases of 14 (tags from
`android-14.0.0_r29` on) have another build system and another emulator device.

As section 11, except:

| | |
|---|---|
| Device | the 64-bit phone in `device/generic/goldfish` (`sdk_phone64_arm64`); the 32-bit side is gone |
| APEX | Android 14 makes `.apex` files only, and its apexd wants to find them (syscalls.md section 22). `mkrootfs.py` unpacks each to `/apex/<name>` with the build's own `debugfs_static`, and `slimapex.py` leaves in the file only what apexd reads: 310 MiB of files become 5 for Google's image. This tag can still build modules as directories, but its init does not know them: `OVERRIDE_TARGET_FLATTEN_APEX` is false here |
| `fastpath.py` | libc's `renameat` is `renameat2` |
| `hwcvsync.py`, `keeplistening.py`, `satellites.py` | the same changes in their new places (`hwc3`, `VsyncSchedule`, `GnssHwListener.cpp`) |
| `oldapps.py` | new: the package manager takes apps made for versions before 6.0, whoever installs them |

As in 11 to 13, telephony, Bluetooth and NFC stay in the image, so
`additionstest` is not for it. The renderControl encoder of every build needs
an entry in nb-run's `PATCHES`; this one's is there.

## 13. Android 15: `nbox15_arm64`

Built on 2027-01-02 (about an hour on 32 processors, still on Ubuntu 18.04,
206 GB of disk, 515 MB) from `android-security-15.0.0_r20`, the line Google's tested image comes from
(`ASV1`). As section 12, except:

| | |
|---|---|
| Name | `lunch` wants a release configuration in it: `nbox15_arm64-ap3a-userdebug`. `build.sh build nbox15_arm64-userdebug` puts it there |
| Device | `device/generic/goldfish/board/emu64a` with `product/phone.mk`, which has the GPS service |
| Disk image | the emulator's `super.img` is built too, and needs room for 3 GiB instead of 1.5; nothing uses it |
| `WITHOUT_CHECK_API` | not set: this build system refuses it |
| `hostmap.py` | the encoder is in `hardware/google/gfxstream/guest` |
| `keeplistening.py` | the same change, in calls written differently |
| `sensoroff.py` | new, for 11 to 15: the emulator's sensors HAL turned every sensor on at its start and never off, so the phone's gyroscope and compass ran for as long as the guest was on the screen. From 13 it also told the host a reading rate that left out the sensor being turned on |
