# Building the guest ROM

Status: card R1 done 2026-11-26: stock `aosp_arm64-eng` builds in 21
minutes on 32 vCPUs (30 GB of source, 56 GB `out/`, 13 GB ccache). Card R2
done 2026-11-27: `nbox_arm64-userdebug` boots under Nestbox to the launcher
(section 4). Card R3 done 2026-11-27: the build becomes a signed `.nbrom`
that the app imports and boots (section 5). Code: `guest/build.sh`,
`guest/device/nbox_arm64`, `guest/mkrootfs.py`.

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
| Sensors HAL | `sensors.ranchu`, `sensors.goldfish` | none (they crash `system_server` without the emulator; card D5) |
| `qemud`, `qemu-props` | built | not built |
| Variant | `eng` | `userdebug`, framework compiled ahead of time |
| Launcher | Launcher2 (`core.mk`) | Launcher3, as in the SDK's emulator images |
| Settings overlay | no lock screen, keyboard with hardware keyboard | the same |

Still the same as the emulator, for card R7: telephony (emulated in Java,
`ro.radio.noril`), Bluetooth, the camera and GPS HALs, `adbd` (it would
start on `ro.kernel.qemu=1`; Nestbox hides the binary, as for any ROM),
ueventd's coldboot (it runs under the shim), the boot animation.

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
day as `YYYY.MM.DD`, fingerprint, id, type, time), signs it with the
project key and bundles the three.

`nb.py rom test` copies the package into the app's files and runs two
instrumented tests: `RomImportTest` imports it through the app's own path
(`VmClient.importRom`, the `:vm` job, `nb-run rom import`) and checks that
it is listed and verified; `VmJobsTest` then makes a virtual phone from
it, boots it until `sys.boot_completed` through `VmService` and deletes
it. Result 2026-11-27: 316 MiB imported in 3.1 s, both tests pass. The
ROM stays installed.

