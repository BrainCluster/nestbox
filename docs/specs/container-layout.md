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
    root/                    the guest's "/"            = ProcState.root
    links/                   hard-link store (SP3)      = ProcState.links
    run/                     supervisor sockets         = ProcState.sock_dir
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
  "profile": ["goldfish"],
  "env": { "ANDROID_DNS_MODE": "local" },
  "boot_props": { "ro.kernel.qemu": "1", "ro.hardware": "ranchu" },
  "settings": { "gpu": true, "clipboard": true }
}
```

`settings` are the user's choices, read only by the app (settings-logs.md
section 1). `display` is the guest's screen; the app passes it to the
supervisor as `--display WxH@DPI` (display-input.md section 10). Missing
or out of range, it is 720 × 1280 at 320 dpi.

Files the supervisor writes at boot, besides `log/` and `run/`:
`init.pid`, `display` (the running mode, `WxH@DPI`), `cmdline`, `mounts`,
`filesystems`, `fstab` and `default.prop`, which the shim shows the guest
in place of its own files.

`root_path` is the absolute host path the container was last started at. If
it differs from the real path at start, the supervisor runs the symlink
fix-up pass (SP3 section 5) and rewrites this field.

`profile` strings map to `ProcState.profile` bits:

| String | Bit | Meaning |
|---|---|---|
| `goldfish` | 0 | emulator pipe devices present |
| `legacy-alarm` | 1 | `/dev/alarm` (Android ≤ 5.x) |
| `legacy-logger` | 2 | `/dev/log/*` (Android ≤ 4.4) |
| `hwbinder` | 3 | hwbinder and vndbinder contexts (Android ≥ 8) |
| `anon-copy` | 4 | loader maps ELF segments into anonymous memory (SP1 section 5) |
| `trace` | 5 | log unhandled and failing traps |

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
cover the payload. `abis` must include `arm64-v8a`. `id`: lowercase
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

Deleting a container removes its directory with `nb-run delete` (`rmtree.rs`).
It never follows a symlink: absolute guest links point into the host, and
`/sdcard/Shared` points at the phone's shared storage, whose files must
survive. Directories without write permission are made writable first.
