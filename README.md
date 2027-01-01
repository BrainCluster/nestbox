<p align="center">
  <img src="docs/assets/logo.svg" width="128" height="128" alt="Nestbox logo: a nest box with a phone inside">
</p>

<h1 align="center">Nestbox</h1>

<p align="center">
  <b>Older Android versions, running as an app on your phone.</b><br>
  No root, no ads, no accounts, no telemetry. Free software (GPL-3.0).
</p>

<p align="center">
  <a href="https://github.com/BrainCluster/nestbox/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/BrainCluster/nestbox?color=4fb3a9"></a>
  <img alt="Android 10 or later, arm64" src="https://img.shields.io/badge/host-Android%2010%2B%20arm64-2f857c">
  <img alt="Licence: GPL-3.0" src="https://img.shields.io/badge/licence-GPL--3.0-1c242c">
</p>

Nestbox runs a complete Android system (Android 4.4 KitKat up to Android 14)
inside an ordinary app. Each **virtual phone** boots its own init, system
server, launcher and apps, with its own storage, settings and installed
apps, and you use it full screen like a second phone. Old games and apps
that no longer install or start on a modern phone run in it as they did on
the phones they were made for.

There is no hypervisor and nothing is emulated instruction by instruction:
the guest's code runs directly on the phone's CPU, as processes of the
Nestbox app, and the GPU draws its screen. On phones without 32-bit support,
32-bit code is translated.

> **Status: alpha.** The virtual phones work well, and the app's own
> screens are still being built. Expect rough edges, and back up what you
> keep in a virtual phone.

## Screenshots

Virtual phones, as they show on the phone (screenshots from a Poco F3):

<table>
  <tr>
    <td align="center"><img src="docs/assets/screens/android-4.4.png" width="180" alt="Android 4.4 home screen"><br>Android 4.4</td>
    <td align="center"><img src="docs/assets/screens/android-5.1.png" width="180" alt="Android 5.1 home screen"><br>Android 5.1</td>
    <td align="center"><img src="docs/assets/screens/android-7.1.png" width="180" alt="Android 7.1 home screen"><br>Android 7.1</td>
  </tr>
  <tr>
    <td align="center"><img src="docs/assets/screens/android-9.png" width="180" alt="Android 9 home screen"><br>Android 9</td>
    <td align="center"><img src="docs/assets/screens/android-11.png" width="180" alt="Android 11 home screen"><br>Android 11</td>
    <td align="center"><img src="docs/assets/screens/android-13.png" width="180" alt="Android 13 home screen"><br>Android 13</td>
  </tr>
</table>

Games of the Android 4 era, drawn by the phone's GPU in an Android 4.4
virtual phone:

<table>
  <tr>
    <td align="center"><img src="docs/assets/screens/game-cut-the-rope.jpg" width="180" alt="Cut the Rope"></td>
    <td align="center"><img src="docs/assets/screens/game-wheres-my-water.jpg" width="180" alt="Where's My Water?"></td>
    <td align="center"><img src="docs/assets/screens/game-temple-run.jpg" width="180" alt="Temple Run"></td>
  </tr>
  <tr>
    <td align="center" colspan="2"><img src="docs/assets/screens/game-angry-birds.jpg" width="368" alt="Angry Birds, in landscape"></td>
    <td align="center"><img src="docs/assets/screens/android-9-recents.png" width="180" alt="Recents in Android 9"><br>Recents, Android 9</td>
  </tr>
</table>

## Features

**Android versions**

- Android 4.4, 5.1, 7.1, 9, 11, 12 and 13, from Nestbox's own ROMs, built
  from AOSP and attached to every release. Install one in the app with
  **Download ROM…** or **Import ROM…**; ROMs are signed, and **Check for
  updates** offers newer builds.
- Several virtual phones, each with its own data, screen size and
  settings, made from any installed ROM. Up to three run at the same
  time, each in its own window in the phone's recent apps.
- 32-bit Android: Android 4.4 (32-bit only) and the 32-bit side of the
  others run on 64-bit-only phones, through a translator built on
  [Dynarmic](https://github.com/dima-xd/dynarmic). Phones that still run
  32-bit code natively use it directly.

**Using a virtual phone**

- Full-screen display with multi-touch, the Back, Home and Recents keys,
  the phone's volume keys, and screen rotation.
- Graphics through the phone's GPU (OpenGL ES 2.0, and 3.0 on Android 9 and
  later if the phone has it, with the Android emulator's renderer ported to
  run on the phone), or on the CPU where the GPU cannot run it.
- Internet through the phone's connection, shown to apps as Wi-Fi.
  Optional ad blocking per virtual phone (on by default).
- Sound on the phone's speaker or headphones, and the phone's microphone
  (Nestbox's own ROMs).
- The phone's accelerometer, gyroscope and compass, and its battery level.
- Typing with the virtual phone's own keyboard, and a clipboard shared
  both ways with the phone.
- Root for apps inside the virtual phone, as a per-phone setting (Nestbox's
  own ROMs).

**Apps and files**

- Install an APK into a virtual phone from any file manager or browser
  download (**Open with Nestbox** or **Share**), or with **Install app…**.
- `/sdcard/Shared` in each virtual phone is a folder on the phone, which
  the phone's file manager and a PC over USB can reach.

**Privacy and distribution**

- No accounts, no ads, no telemetry. Nestbox itself goes online only to
  ask GitHub for a newer version when you open it, which you can turn off in
  the menu, and for what you download.
- No Google apps or services are included. You can install microG or any
  app store yourself.
- Reproducible builds: the release APK can be rebuilt byte for byte from
  its tag, for F-Droid and anyone who wants to check
  ([docs/specs/release.md](docs/specs/release.md)). Obtainium picks up
  releases directly.

## How it works

Every guest process is an ordinary process of the Nestbox app, started by
a small loader. A syscall shim in each one, built on seccomp, makes the
unmodified Android userspace believe it owns a machine: it maps paths into
the virtual phone's folder, presents fake user IDs and mounts, and sends
device access to replacements for the kernel drivers Android needs. A
supervisor process implements binder (Android's IPC) and the emulator's
devices (graphics pipe, input, sound, sensors), and the app's renderer
turns the guest's OpenGL ES calls into calls to the phone's GPU.

See [docs/PLAN.md](docs/PLAN.md) for the architecture and
[docs/specs/](docs/specs/) for the details of each part.

## Getting started

1. Download `nestbox-<version>.apk` from the
   [latest release](https://github.com/BrainCluster/nestbox/releases/latest)
   and install it.
2. In Nestbox, tap **Download ROM…**. The suggested address is the newest
   Android 7.1 ROM; the release lists the others (4.4, 5.1, 9, 11, 12, 13),
   whose addresses work too. Or download a `.nbrom` file and use
   **Import ROM…**.
3. Make a virtual phone from the ROM, start it, and open its screen.
   The first boot takes longer than the next ones, while Android prepares
   its apps.

**Requirements:** a phone with Android 10 or later and a 64-bit ARM CPU,
and free storage for the ROM and each virtual phone (a ROM download is
150 to 450 MB, a virtual phone grows with what you install). 6 GB of RAM or
more is comfortable. Developed and tested on a Poco F3 (Snapdragon 870)
and a Poco F6 (Snapdragon 8s Gen 3, no 32-bit support).

## Limitations

- **Not a security sandbox.** Every process of every virtual phone runs as
  the Nestbox app, so they are not isolated from each other or from
  Nestbox's own data. Do not use a virtual phone to contain apps you do not
  trust.
- No Google Play services, and no mobile network, calls or SMS.
- No camera, GPS or Bluetooth.
- Speed: native code runs at full speed; on phones without 32-bit support,
  32-bit code is translated and slower.

Release notes are in [docs/releases/](docs/releases/), and the work in
progress is tracked in [docs/TASKS.md](docs/TASKS.md).

## Building and testing

Requirements: JDK 17, Android SDK (platform 36, build-tools 36, NDK 29),
Rust stable with targets `aarch64-linux-android` and `armv7-linux-androideabi`,
`cargo-ndk`, Python 3.

```
python tools/nb.py doctor      # check tools and the connected phone
python tools/nb.py build       # native programs + debug APK
python tools/nb.py install
python tools/nb.py test t_pass # run a test program in shell and app sandboxes

python tools/nb.py rootfs fetch 25   # Android 7.1 emulator image -> rootfs tar (needs root on the phone)
python tools/nb.py guest setup       # unpack it inside the app
python tools/nb.py guest test m1     # guest conformance suite
python tools/nb.py guest test m2 --boot   # boots the guest, then binder and ashmem checks
python tools/nb.py guest test m3 --boot 2  # headless boot: pm, am, services
python tools/nb.py guest test m4 --boot 2  # launcher, storage, input device
python tools/nb.py guest test m5 --boot 2  # network: DNS, TCP, HTTP, framework network
python tools/nb.py guest boot --keep  # leave a guest running; `guest stop` ends it
                                      # (--display 1080x1920@420: another screen)
python tools/nb.py guest displaytest # screen size, density and touch of a running guest
python tools/nb.py guest uitest      # taps, keys and swipes against the running guest
python tools/nb.py guest installtest # APK install from the phone, /sdcard/Shared
python tools/nb.py guest audiotest   # a 440 Hz tone from a guest app (after installtest)
python tools/nb.py guest keytest     # typing, paste and copy in a guest text field (after installtest)
python tools/nb.py rom pack --push   # signed .nbrom of the dev image, copied to the phone
python tools/nb.py instrument        # the app's instrumentation tests; keeps the app's data
python tools/nb.py licences          # regenerate the licences screen after changing a dependency
                                     # (never use Gradle's connectedAndroidTest: it uninstalls the app)
python tools/nb.py guest tap 360 640 # also: swipe X1 Y1 X2 Y2 [MS], key CODE, fps [S]
python tools/nb.py guest screenshot out.png   # needs adb root
python tools/nb.py guest script file.sh       # run a shell script in the guest
python tools/nb.py guest sh          # interactive guest shell
```

## Licence

Nestbox is free software under the GNU General Public License, version 3
(see `LICENSE`).

`renderer/emugl/` is the Android emulator's host renderer, under the
Apache License 2.0; the licence notice is at the top of each of its files,
and `renderer/README.md` lists what was changed.
