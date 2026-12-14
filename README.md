# Nestbox

An open-source Android app that runs a complete older Android system as
ordinary processes inside its own sandbox, without root. Working name.

Status (release 0.2.3): virtual phones run Android 4.4, 5.1, 7.1, 9, 11,
12 and 13, from Nestbox's own ROMs (attached to each release; install one
in the app with **Import ROM…** or **Download ROM…**). The app shows a
virtual phone's screen and passes touch, keys and the phone's sensors to
it. The guest renders with the phone's GPU through the ported emulator
renderer in `renderer/`, or on the CPU where the GPU cannot run it. Guests
have internet through the phone's connection and sound on the phone; apps
install into them from the phone ("Open with Nestbox", or Install app… in
Nestbox), and a guest's `/sdcard/Shared` is a folder on the phone. On
phones without 32-bit support, 32-bit apps and whole 32-bit systems run
translated. Release notes are in [docs/releases/](docs/releases/).

- [docs/PLAN.md](docs/PLAN.md): architecture and roadmap
- [docs/TASKS.md](docs/TASKS.md): task cards
- [docs/specs/](docs/specs/): contracts between components
- [docs/spikes/](docs/spikes/): measured results from the reference phone

## Building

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
