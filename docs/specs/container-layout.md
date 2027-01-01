# SP8 — Container layout and ROM package format

Status: accepted for M1. The ROM package signature part is used from M5 (card K5).

## 1. Directories in the app's data

```
<filesDir>/
  roms/<rom-id>/
    rom.json                 manifest (section 3)
    rootfs.tar.zst           the package payload, kept for creating new containers
  containers/<container-id>/
    container.json           config (section 2)
    rom.json                 copy of the ROM's manifest (section 2.1)
    precompiled              the ROM's precompiled files in root/ (section 4.1)
    root/                    the guest's "/"            = ProcState.root
    links/                   hard-link store (SP3)      = ProcState.links
    run/                     supervisor sockets         = ProcState.sock_dir
    power_supply/            the guest's battery (section 2.3)
    log/
      supervisor.log
      kmsg.log               guest writes to /dev/kmsg
```

`<container-id>` and `<rom-id>` match `[a-z0-9][a-z0-9-]{0,31}`.

Keep the path short: unix socket addresses are limited to 107 bytes (SP3
section 8). `run/` socket names are at most 12 characters.

`run/` is emptied on every start. Sockets in it:

| Name | Type | Purpose |
|---|---|---|
| `ctl` | `SOCK_SEQPACKET` | shim → supervisor control requests (mount table, `kill(-1)`, `reboot`) |
| `binder` | `SOCK_SEQPACKET` | binder broker (SP5 section 5). `hwbinder` and `vndbinder` will get their own |
| `dev` | `SOCK_SEQPACKET` | emulated devices: framebuffer hand-out, input device readers (display-input.md section 3) |
| `gl` | `SOCK_SEQPACKET` | the GPU renderer in the app; exists only with `--gpu` (display-input.md section 9) |
| `audio` | `SOCK_SEQPACKET` | the app's audio player: the guest's sound as raw PCM (audio.md) |
| `clip` | `SOCK_SEQPACKET` | clipboard sharing with the app and `nb-run clip` (clipboard-keyboard.md) |
| `host` | `SOCK_SEQPACKET` | the app's display: framebuffer and input (display-input.md section 4) |
| `dnsproxyd`, `fwmarkd`, `netd` | `SOCK_STREAM` | network services for the guest (network.md); `netd` appears once the guest's own netd is up |
| `pipe` | `SOCK_STREAM` | goldfish pipe multiplexer (syscalls.md section 15.2). **Exists; holds connections, no services yet** |
| `input0` | `SOCK_SEQPACKET` | virtual touchscreen and keys |
| `log` | `SOCK_DGRAM` | `/dev/kmsg` and `/dev/pmsg0` sink |

## 2. `container.json`

```json
{
  "version": 1,
  "id": "main",
  "name": "Work phone",
  "rom": "aosp-7.1-arm64",
  "created": 1795700000000,
  "root_path": "/data/user/0/org.nestbox.app/files/containers/main/root",
  "display": { "width": 720, "height": 1280, "dpi": 320 },
  "settings": { "gpu": true, "clipboard": true }
}
```

What the ROM says about the guest is not in `container.json`. It comes
from the container's own copy of its ROM's manifest (section 2.1).

`settings` are the user's choices, read only by the app (settings-logs.md
section 1). `display` is the guest's screen; the app passes it to the
supervisor as `--display WxH@DPI` (display-input.md section 10). Missing
or out of range, it is 720 × 1280 at 320 dpi.

Files the supervisor writes at boot, besides `log/` and `run/`:
`init.pid`, `display` (the running mode, `WxH@DPI`), `cmdline`, `mounts`,
`filesystems`, `fstab`, `default.prop` and (section 2.2)
`vendor-manifest.xml`, which the shim shows the guest
in place of its own files.

`root_path` is the absolute host path the container was last started at. If
it differs from the real path at start, the supervisor runs the symlink
fix-up pass (SP3 section 5) and rewrites this field.

### 2.1 The ROM's profile

Card E0 (2026-11-28). A container keeps a copy of its ROM's manifest at
`<container>/rom.json`, made when it is created
(`nb-run extract <rootfs> <dir> --rom <roms/id/rom.json>`, which checks the
manifest before it unpacks anything). The boot reads the copy, so an update
of the ROM (section 3.0.1) does not change phones made from the old build.
A container without the copy (the development `main` of
`nb.py guest setup`, and phones made before E0) boots with the profile
every ROM had until then (`profile::Rom::legacy`): Android 7.1, `goldfish`,
`ro.hardware=ranchu`, `ro.kernel.qemu=1`.

`nb_supervisor::profile` turns the manifest into the boot:

- **`profile`:** names to `ProcState.profile` bits (table below). A name
  that is unknown, or that this runtime does not implement yet, makes the
  ROM `Unsupported` at import ("needs a newer Nestbox"), before its payload
  is read.
- **`boot_props`:** they go where init reads them. `ro.hardware=H` becomes
  `androidboot.hardware=H`, `ro.boot.X=V` becomes `androidboot.X=V`, and
  `ro.kernel.X=V` becomes the plain word `X=V` on `/proc/cmdline`. Other
  `ro.` properties are added to the guest's `default.prop`, which init
  loads first (for `ro.`, the first value set stays). The rest go into a
  copy of the image's `/vendor/build.prop`, the last file init loads, so
  that they override the image's; without a vendor `build.prop` (Android
  7.1) they go into `default.prop` too.
  - Nestbox adds its own words: `androidboot.selinux=permissive` (the shim's
    SELinux is a permissive fake), `qemu.gles=1` with `--gpu` (`goldfish`
    only), and `androidboot.nestbox.su=1` with `--su`. A ROM cannot set
    these.
  - Names are checked: under 32 bytes before Android 8 (`PROP_NAME_MAX`).
    Values have no spaces and are at most 91 bytes.
  - `ro.hardware` also names the fstab the supervisor replaces
    (`/fstab.<hardware>` and `/fstab.<hardware>-noencrypt`).
- **`env`:** added to the first guest process's environment, after
  Nestbox's own variables (`PATH`, `ANDROID_ROOT`, `ANDROID_DATA`, `HOME`,
  `INIT_SECOND_STAGE`, `TERM`), which it cannot replace. `PATH` is init's
  for the version: 7.1's puts `/vendor/bin` second, but Android 8 and later
  (`android_api` 26 and up) put the vendor's directories last, as bionic's
  `_PATH_DEFPATH` does. Android 9's `/vendor/bin/sh` replaces `PATH` with the
  vendor's directories, so with 7.1's order a plain `sh` lost the system's
  programs.

| String | Bit | Meaning | Implemented |
|---|---|---|---|
| `goldfish` | 0 | the emulator's hardware: `/dev/goldfish_pipe` (and its other names) and `/dev/eac` exist, the emulator image's HAL names are substituted (gralloc, legacy audio), and `--gpu` sets `qemu.gles=1` | yes |
| `legacy-alarm` | 1 | `/dev/alarm` (Android ≤ 5.x), card D4 | no |
| `legacy-logger` | 2 | `/dev/log/*` (Android ≤ 4.4), card D4 | no |
| `hwbinder` | 3 | hwbinder and vndbinder contexts (Android ≥ 8), card B11 (binder-wire.md, addendum B11) | yes |
| `anon-copy` | 4 | loader maps ELF segments into anonymous memory (SP1 section 5) | no |
| `trace` | 5 | log unhandled and failing traps | only from `nb-run run --trace`, never from a ROM |

Without `goldfish` the shim treats the emulator's device paths as ordinary
paths: they do not exist.

Tested 2026-11-28. Unit tests (`profile`, 8): the two real 7.1 manifests
and the built-in profile give exactly the command line and bits of before
E0, for every combination of `--gpu`, `--su` and `--trace`; boot properties
are routed as above; unimplemented profiles and Nestbox's own properties
are refused at import. On the phone: `VmJobsTest` creates a phone through
the app (with the copy) from each installed ROM, Google's image and
Nestbox's own, and boots it. `main`, without a copy, shows the command line
of before (`androidboot.hardware=ranchu androidboot.selinux=permissive
qemu=1 qemu.gles=1`); `guest test m4` passes 17/17 and `additionstest` 7/7.

### 2.2 The kernel a Treble image is shown

Card E9 (2026-11-29). Android 8 and later check at boot that the kernel
meets the framework's compatibility matrix (libvintf reads the `uname`
release and `/proc/config.gz`). When it does not, system_server shows
"There's an internal problem with your device" (`Build.isBuildConsistent`,
logged as "Vendor interface is incompatible, error=1"). The guest runs on
the phone's kernel, usually newer than any the image lists (Android 9
lists 4.4, 4.9 and 4.14; the test phone has 4.19), and an app cannot read
the kernel's configuration.

The kernel the guest sees is Nestbox's, so it is the one the image asks
for. `nb_supervisor::vintf` reads the image's matrix,
`system/etc/vintf/compatibility_matrix.<level>.xml` for the vendor
manifest's `<kernel target-level>`, or its `target-level` when it has none
(otherwise `system/compatibility_matrix.xml`). Since Android 11 the kernel
is checked against the matrix of its own level: the emulator's vendor is
level 3 with a level 5 kernel (card E11). It takes the newest kernel
version the matrix names in the phone kernel's major.minor series, or the
newest of all when the series is not listed, so that a guest which tunes
itself by `uname` sees the real kernel's features. It then collects the
options of every entry for that version whose conditions hold on an arm64
kernel:

- `ProcState.kernel_release` (state version 3): the shim's `uname` returns
  that release (`4.14.42` for Android 9); the other fields are the host's.
- `<container>/kernel-config`: those options as a kernel `.config`, bound
  to `/proc/config.gz` (zlib's `gzopen` reads a plain file as it is).

An image without a matrix (Android 7.1) has neither: `uname` is the host's,
and there is no `/proc/config.gz`. Unit tests: `vintf` (6), one of them on
Android 9's matrix (`fixtures/compatibility_matrix.3.xml`).

The vendor manifest lists the HALs the image has, and a client of a listed
one waits for it for ever. The 64-bit only ROMs (Android 12 and 13) list
the OMX codec service, which AOSP builds for 32-bit only: mediaserver
waited for it when it made the codec list, and every process that asked
for a codec waited for mediaserver, MediaProvider at its start among them.
For an image that lists `android.hardware.media.omx` with no such service
in `/vendor/bin/hw`, the boot binds a copy of the manifest without that
entry (`<container>/vendor-manifest.xml`), and one of the framework matrix
for the manifest's `target-level`, which requires OMX (without that,
"There's an internal problem with your device" at every boot), and sets
`debug.stagefright.ccodec=4`, whatever the ROM says, so that the codecs
are Codec2's, and `debug.stagefright.c2inputsurface=-1`, so that an
encoder's input surface does not come from OMX either (`screenrecord`
crashed on Android 12). Android 14 has no OMX service and lists none; it
gets the two properties too (without them no sound file could be decoded).

The files bound into the guest (this section's and the others') are written
at boot. A command that joins the running guest (`nb-run run` without
`--boot`: the app's `GuestShell`, `nb.py guest`) leaves those that exist as
they are. Until 2026-12-25 it wrote most of them again, and a guest process
that read one at that moment found it empty or missing: Android 13's
system_server aborted when it opened a BPF map (`run/bpf`), and the guest's
system restarted.

### 2.3 The guest's battery

Card E9 (2026-11-29). The guest's healthd finds its battery and chargers
in `/sys/class/power_supply`, which an app cannot read on the phone.
Without them the guest has no battery: SystemUI shows a battery with "!",
and BatteryService reports `present: false`.

The supervisor binds the directory to `<container>/power_supply/`, with
the kernel's files for three supplies:

| Supply | Files |
|---|---|
| `ac` | `type` (`Mains`), `online` |
| `usb` | `type` (`USB`), `online` |
| `battery` | `type` (`Battery`), `present`, `status`, `health`, `capacity`, `technology`, `voltage_now` (µV), `temp` (0.1 °C) |

nb-run writes the missing files at every start: a full battery on mains
power. While the app runs a guest, `BatterySync` (in `:vm`) overwrites
them from the phone's `ACTION_BATTERY_CHANGED` broadcasts, each file
replaced whole (a renamed temporary file).

The guest is always on mains power (`ac/online` 1, `usb/online` 0); only
the battery follows the phone: level, health, temperature, voltage, and
status `Charging` or `Full` as the phone's, otherwise `Not charging`.

The battery mode is a setting of the virtual phone (`battery` in
`container.json`, settings-logs.md section 1), default `host`:

- `host`: as described above, the battery follows the phone.
- `simulated`: the battery shows the chosen charge (`batteryLevel`, 0-100)
  and charging state (`batteryCharging`: `Charging` on mains power, else
  `Not charging`); the phone's battery is not read. Voltage 3800000 µV,
  temperature 25 °C, health `Good`.
- `off`: the guest has no battery (`present` 0, `capacity` 0); it is on
  mains power only.

A change of the setting reaches a running guest: `BatterySync` rewrites the
files and, for `simulated` and `off`, tells the guest's BatteryService with
a shell command (healthd alone reads the files only on its own schedule).
`BatterySync` is event-driven: it listens to the phone's battery broadcasts
and to `container.json` (a `FileObserver` on the container's folder), and
polls nothing.

`host` sends no command at all: the guest's healthd delivers the phone's
level, voltage, temperature and health as it always has. Switching from
another mode back to `host` sends one `reset` (`cmd battery reset`, or
`dumpsys battery reset` before Android 8.0), so healthd's readings reach
the guest again after the frozen state of `set`; nothing else is sent.

Which command, by the guest's Android version (its `rom.json`'s
`android_api`, else `ro.build.version.sdk`):

| Guest | Command | Notes |
|---|---|---|
| Android 8.0+ (API 26+) | `cmd battery set ac/usb/status/level/present ...`, `cmd battery reset` | `present` is settable: `off` takes the battery away |
| Android 7.1 (API 25) | `dumpsys battery set ac/usb/status/level ...`, `dumpsys battery reset` | `cmd battery` exists but prints `Unknown set option: present` (exit code 0) and leaves the battery present, so `present` is never sent; `off` is done through the files only (healthd reads `present` 0 and `capacity` 0 together) |
| Android 4.4, 5.1 (API 19, 22) | `dumpsys battery set ac/usb/status/level ...`, `dumpsys battery reset` | no `cmd` at all |

Every `set` runs BatteryService's checks at once. On Android 13
(`shouldShutdownLocked`: present, level 0, not charging -> shutdown) the
commands are ordered to never pass through that state: for a present
battery `level` and `status` go before `present 1`, and a battery being
removed goes `present 0` first. Before Android 8.0 the check is
`level == 0 && !powered`, so mains power goes first there. A simulated
battery that is not charging shows at least 1% for the same reason. The
guest stays on mains power in every mode (`ac` 1, `usb` 0), as its files
say: on battery its screen would turn off as described above, and a
simulated battery that does not charge is `Not charging` (status 4), as a
plugged-in battery that does not charge.

`off` cannot be told to a guest before Android 8.0 with a command (its
BatteryService cannot take the battery away); the files say `present` 0
and `capacity` 0 and healthd reads them on its own schedule, so the guest
shows no battery within a minute, without its level ever being set to 0 by
a command. On Android 8.0+ `off` sends `present 0`, `level 0` and
`status 1` at once.

A command that fails, or whose output says it was not understood
(`Unknown set option`, `not found`, ...), is tried at most three times, two
seconds apart; after that the state is given up until the setting or the
phone's battery changes again (the files are already right). Switching
mode back from a frozen `set` sends `reset`, so the guest is never left
ignoring healthd.
The reason is the guest's screen. The images keep it on while plugged in
(`stay_on_while_plugged_in` 1, as on the emulator, and as healthd reports
a device without a battery). On battery it turns off after a minute, and
a touch does not wake it, so the app's display stays black (seen on
2026-11-29 while the guest's charger followed the phone's).

### 2.4 SELinux classes for Android 5

Card E5 (2026-11-30). The fake selinuxfs (`<container>/selinuxfs`, bound
to `/sys/fs/selinux`) is permissive: the shim answers every `access`
query with "all allowed". From Android 6.0 on, libselinux also allows a
check of a class it cannot find, as `deny_unknown` is 0, so the fake has
no class definitions. Android 5's `selinux_check_access` denies such a
check instead, and servicemanager asks it before every registration: it
refused every service, and system_server stopped on the first one.

For a ROM below API 23, nb-run writes `class/<name>/index` and
`class/<name>/perms/<perm>` for Android 5.1's 86 classes
(`nb-supervisor/src/selinux_classes_5.txt`, from external/sepolicy
`security_classes` and `access_vectors` of android-5.1.1_r1;
`profile::Rom::selinux_classes`). The numbers only have to resolve: the
`access` answer allows every permission bit.

Android 5's init has no second stage either: it loads `/sepolicy` itself
on every start, by writing it to `/sys/fs/selinux/load`. The shim gives
that file `/dev/null` (a pipe, as for the other transaction files, held
only 64 KB of the 120 KB policy, and the write blocked for good).

### 2.5 The SD card of Android 5

Card E5 (2026-11-30). The emulator images of Android 5 keep external
storage on an SD card: a block device that vold mounts and a FUSE daemon
serves at `/storage/sdcard`. A container has neither (nb-run's fstab has
no vold entries), so MountService reports the card unmounted and apps have
no external storage.

For a ROM below API 23 the profile adds `PROFILE_VOLD_STUB`:

- The shim sends a `connect` to `/dev/socket/vold` to `run/vold`, where
  the supervisor answers vold's clients (MountService, `vdc`;
  `nb_supervisor::voldproto`): one volume, `sdcard /storage/sdcard`,
  mounted; `volume mkdirs` makes the directory; mount, unmount and
  format change nothing; no ASEC or OBB containers; `cryptfs` commands
  end with `200 <result>` as vold's do (a failure code made MountService
  throw, which stopped system_server). The guest's vold keeps running,
  without clients.
- `/storage/sdcard` and vold's path for it, `/mnt/media_rw/sdcard`, are
  bound to `<container>/root/data/media/0`, where Android 6 and later keep
  their emulated storage: the same files, and the shared folder's link
  (`/sdcard/Shared`) at the same place.
- `root/data/.layout_version` is written as `1` if it is missing. Without
  it Android 5's installd takes `/data` for a single-user one and moves
  all of `/data/media` into `/data/media/0` on the first boot, so the card
  ended up in `/data/media/0/0`.

healthd reads the files at start and then once a minute (its fast
interval, on mains; on battery its awake poll has the same interval).
No uevents are sent, so a change shows in the guest within a minute.

### 2.6 Android 4.4

Card E4 (2026-12-01), Google's `armeabi-v7a-19_r05` image. A ROM below
API 21 gets these profile bits (`profile::Rom::boot`):

- **`binder7`**: binder protocol 7 (binder-wire.md, addendum E4).
- **`legacy-logger`**: Android 4.4 logs to the kernel's logger,
  `/dev/log/{main,events,radio,system}`, not to logd. nb-run creates the
  four nodes (logcat looks before it opens them), and the shim sends
  every open to the supervisor (`nb-supervisor/src/logger.rs`), over the
  device socket:
  - A writer's open is a connection (`logw:<buffer>`) that carries one
    message per packet. The supervisor stamps each with the sending
    process's pid (`SO_PASSCRED`: zygote's children share its
    descriptor) and the time, keeps it in the buffer's ring (256 KiB each)
    and appends it as text to `<container>/log/logcat.txt` (the previous
    boot's is `logcat.txt.1`; a new file past 8 MB).
  - A reader's open (`logr:<buffer>`) gets back a socket that already
    holds the buffer's entries, one `struct logger_entry` per `read`, and
    then every new one. Pending writes, and writers not yet accepted, are
    taken in first, so an entry is readable once its write has returned.
    The pair's buffer is as large as the phone allows (`wmem_max`): each
    queued entry also costs about 1 KiB of kernel overhead, and with room
    for the bytes alone the newest entries of a full buffer were lost.
  - The logger's ioctls are answered by the shim (`dev::log_ioctl`): the
    buffer size, the unread bytes of a reader, the next entry's length,
    and `LOGGER_FLUSH_LOG`, sent to the supervisor as a `\0nb-flush`
    packet (`logcat -c`).
- **`uniprocessor`** (in the ROM's manifest): the image is built for one
  CPU, without memory barriers. The supervisor keeps every guest thread on
  one CPU (`nb-supervisor/src/cpupin.rs`): one of the slowest cluster,
  which Qualcomm's `core_ctl` never parks, and in the `background` cpuset
  where possible (CPU 2 on the F3). A keeper thread pins threads again
  after the kernel resets their affinity (a parked core, a cpuset change),
  and `nb-run run` pins a joining command before it starts. On several
  cores, Dalvik processes corrupted their heaps within a boot or two.

The manifest for the image (`nb.py`, `GUEST_PROFILES["19"]`) also gives
Dalvik its heap sizes as boot properties, which the emulator set through
qemu-props: start 8m, growth limit 96m, size 256m. With Dalvik's default
16 MB the Launcher ran out of memory.

For the emulator image (`goldfish`) below API 21, nb-run binds its own
`/system/etc/audio_policy.conf`: the image's lets apps record at 8 or
16 kHz mono only. Nestbox's lists the usual rates in mono and stereo, and
AudioFlinger opens the HAL at its 8 kHz mono and converts.

Commands that join a running guest (`nb-run run` without `--boot`, on
every version) get the variables the ROM's `init.rc` and
`init.environ.rc` export, as adb's shell does: Dalvik needs
`BOOTCLASSPATH` (`pm` failed without it). Nestbox's own variables and
the ROM manifest's are not replaced.

On Google's 4.4 image the framework sees no network (section 2.6.1).

#### 2.6.1 The network

Programs reach the internet (`ping`, sockets): the network is
Nestbox's, as on every version (network.md). But Android 4.4's
ConnectivityService knows only the networks its framework resources list,
here Wi-Fi and mobile. The emulator's mobile data comes through the radio
stack, which has no modem in a container, so the framework reports no
active network, and apps that ask `getActiveNetworkInfo()` think they are
offline. Android 5 and later get theirs from NestboxNet (a `NetworkAgent`,
API 21). Google's 4.4 image keeps this limit. Nestbox's own 4.4 ROM
lists Ethernet instead and is connected (rom-build.md section 10).

## 3. ROM package

Changed for card K5 (2026-11-26): one file instead of three, so that a
ROM can be picked in a file picker or downloaded in one go.

A ROM is distributed as `<rom-id>.nbrom`: an uncompressed tar with exactly
these entries, in this order:

```
rom.json                manifest (below)
rom.json.minisig        minisign signature of rom.json (absent: unsigned)
rootfs.tar.zst          the root file system (section 3.1)
```

The order lets the importer check the signature before it reads the large
payload, so a refused package costs nothing.

`rom.json`:

```json
{
  "version": 1,
  "id": "nbox-7-1-arm64",
  "name": "Android 7.1.2 (AOSP)",
  "android_api": 25,
  "abis": ["arm64-v8a", "armeabi-v7a"],
  "profile": ["goldfish"],
  "rootfs": { "file": "rootfs.tar.zst", "size": 412345678, "sha256": "<hex>" },
  "init": ["/init"],
  "env": { "PATH": "/sbin:/system/bin:/system/xbin" },
  "boot_props": { "ro.kernel.qemu": "1", "ro.hardware": "ranchu" },
  "min_app_version": 1
}
```

The signature covers the manifest; the manifest's `sha256` and `size`
cover the payload. `abis` must include `arm64-v8a` or `armeabi-v7a`
(Nestbox's 4.4 ROM is 32-bit only, card E4); it lists the code the
ROM contains (`rom pack` takes it from the build), and a manifest without
it counts as `arm64-v8a` alone. Any other ABI means 32-bit programs, which
64-bit-only phones (the POCO F6, Pixels from the 7) cannot run natively:
the kernel refuses them ("Exec format error"). There the app runs them
under `nb-a32` (arm32-translation.md, card Y7): VmService passes
`--translate32` to nb-run, and the home screen notes that the ROM and the
phones made from it (from their copy of the manifest) run translated,
slower. Only an APK without `nb-a32` refuses them as before (2026-11-30):
a warning, a disabled Start button, and VmService ends a start at once
with an error. Nestbox's own ROMs have 32-bit code; Google's
emulator images do not. `id`: lowercase
letters, digits and `-`, at most 32, starting with a letter or digit (it
names the ROM's folder).

### 3.0 Keys and trust

- The app trusts one key, the project's: `keys/rom-signing.pub` in the
  repository, compiled into `nb-run` (`rompkg::PROJECT_KEY`). Its secret
  half lives outside the repository, in the maintainer's
  `~/.nestbox/rom-signing.key` (made by `tools/nb-sign`, minisign format,
  unencrypted; `minisign -C` can add a password).
- A package with a signature that does not verify is always refused.
- A package without a signature is imported only after the user confirms;
  the ROM is then marked `UNVERIFIED` (a file of that name in its folder)
  and labelled "unverified" in the app.

### 3.0.1 Import

`nb-run rom import <package|-> <roms-dir> [--allow-unsigned]`
(`rompkg.rs`). It checks the manifest (version, id, ABI, app version), then
the signature, then streams the payload into `roms/.import-<id>/` while
hashing it. A wrong size or checksum, or a cut-off package, removes the
partial folder. Only a complete import is renamed to `roms/<id>/`. Exit
status: 0 imported, 2 unsigned (needs the user's yes), 3 bad signature, 4
already installed, 1 anything else. A ROM already installed is replaced
only by a later signed build of it (`build.version`, card R8, release.md
section 7).

The app runs imports in its `:vm` process as a foreground job (host-ipc.md
section 4.1): a background app gets frozen by Android, and its child
processes with it.

`python tools/nb.py rom pack [--push]` makes a signed package from the
development image on the PC (local use only: the emulator image is under
the Android SDK licence); `rom pack --from-build DIR` from Nestbox's own
ROM build (rom-build.md section 5), and `rom test` imports a package
through the app and boots it.
### 3.1 Archive rules

- POSIX `ustar` or `pax` format, zstd-compressed. Entry names start with `./`.
- Entry types: regular file, directory, symlink, hard link, character and
  block device, FIFO. Anything else fails the import.
- `uid`, `gid` and `mode` are the guest-visible values. Names in the
  `uname`/`gname` fields are ignored.
- Paths containing a `..` component, or absolute names, fail the import.
- Symlink targets may be absolute (guest namespace) or relative.
- Extended attributes in pax headers are ignored except
  `SCHILY.xattr.security.capability`, to be stored per SP4 section 7 (not
  read yet; Nestbox's own ROM does not write it).

### 3.2 Development images

During M1–M5 the rootfs comes from `python tools/nb.py rootfs fetch 25`
(spike S5), which produces an uncompressed tar following the same rules. The
extractor accepts plain `.tar` as well as `.tar.zst`. No manifest exists for
these; the supervisor's test CLI takes the settings as arguments.

## 4. Creating a container (card U1 + U2; in the app K4)

The app does steps 1, 2 and 6 with `nb-run extract roms/<rom>/rootfs.tar.zst
containers/<id>` (it reads `.tar.zst` and plain `.tar`), then writes
`container.json`. The supervisor does the rest at every boot.


1. Create the directory tree of section 1.
2. Extract the rootfs into `root/` per SP4 section 9.
3. Create mount-point directories if missing: `dev`, `proc`, `sys`, `data`,
   `cache`, `mnt`, `storage`, `dev/socket`, `dev/__properties__` (directory or
   file as the guest's init creates it), `dev/pts`.
4. Replace `root/proc`, `root/sys` and the host-device entries with the
   symlinks required by SP3 section 4.
5. Create device placeholders for every entry of the device table.
6. Write `container.json`.

### 4.1 The ROM's precompiled code

Android 14's ART Service deletes, in its cleanup (the phone's overnight
maintenance), every `oat/<isa>/*.odex`, `*.vdex` and `*.art` in an app's
data that it does not know: its rule for apps' own compiled code. A
virtual phone's system is in Nestbox's data, so the guest loses the
precompiled code of its framework and system apps. Their jars and APKs
have no `classes.dex` left beside it, and system_server stops on its
first class: the zygote restarts forever (seen 2026-12-04 on the F6,
Android 16, with Google's 7.1 image). The boot image in
`system/framework/<isa>/` is not in an `oat/` directory and stays.

`nb-run extract` writes `precompiled`: those files of the ROM
(`rompkg::precompiled_path`), one path per line, relative to `root/`.
It also keeps a copy of each in `precompiled.keep/`, beside `root/`:
the path with `/` as `%` and `.zst` added, zstd-compressed (about half
the size: 80 MB for the 147 MB of the 7.1 image), carrying the original's
`user.nb` metadata and mode. ART Service's cleanup does not touch them:
they are in no `oat/<isa>/` directory and have no `.odex` name. Hard
links would take no space, but SELinux denies apps `link` in their data.

Before every boot `nb-run run --boot` checks the listed files:

1. It restores each missing one from its copy, written through a
   temporary file beside it.
2. If some still have no copy, or the container has no list yet (made
   before 2026-12-04), it reads the installed ROM's rootfs once,
   restores those files with their owner and mode, and writes the list.
   It does this only from the very rootfs the container was made from
   (the same `rootfs.sha256` in both manifests): code compiled against
   another build's boot image would not load. Otherwise, and for
   containers without a ROM, it warns and boots as before.
3. It copies every listed file that has no copy yet. A container made
   before the copies (2026-12-10) gets them on its next boot, as long as
   its files are still there, so a later ROM update cannot strand it;
   that first boot takes a few seconds longer.

`supervisor.log` says how many files it restored. The copies are part of
the container's directory and go when it is deleted.

Files the app replaces are not the ROM's any more: where a Nestbox ROM
has its own NestboxNet, the app installs its newer APK and deletes the
ROM's `oat/` for it before every boot (`GuestFiles.install`), and takes
those files off `precompiled` and out of `precompiled.keep/`. Until
2026-12-10 the repair put them back on every boot, reading the whole
rootfs to do it.

Files the guest compiles itself (apps it installed, in `/data/app/*/oat`)
are deleted the same way. The guest compiles them again or runs them
from their APKs.

Deleting a container removes its directory with `nb-run delete` (`rmtree.rs`).
It never follows a symlink: absolute guest links point into the host, and
`/sdcard/Shared` points at the phone's shared storage, whose files must
survive. Directories without write permission are made writable first.
