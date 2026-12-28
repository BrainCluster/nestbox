# Settings, logs and licences

Status: accepted for M5 (card K7), 2026-11-26.
Code: `app/.../SettingsScreen.kt`, `SettingsActivity.kt`, `LogExport.kt`,
`Licences.kt`; `Library.updateContainer`; `tools/nb.py licences`.

## 1. Per virtual phone

Each container card on the home screen has "Settings". The settings live
in `container.json` under `settings` (container-layout.md section 2):

| Key | Default | Meaning |
|---|---|---|
| `gpu` | true | render with the phone's GPU; false: in software |
| `clipboard` | true | share the clipboard with the phone (clipboard-keyboard.md); false: `VmService` does not connect `run/clip` |
| `su` | false | root for apps: `VmService` passes `--su` to nb-run, and apps in Nestbox's own ROM can use `su` (rom-build.md section 7); off, `su` is hidden. Root in the guest gives nothing on the phone |
| `blockAds` | true | name lookups of known ad servers fail at once (network.md section 3.1): `VmService` passes `--block-ads` to nb-run; false: apps reach them as on a phone |
| `translate32` | false | run the system's 32-bit code under `nb-a32` on a phone that runs it itself (arm32-translation.md section 3.8): `VmService` passes `--translate32` to nb-run. Shown only for systems with 32-bit code on phones with 32-bit support; 64-bit-only phones always translate, and the screen says so |
| `angle` | true | on a Mali GPU (the GL vendor/renderer string, from a throw-away EGL context), for every guest version: `VmService` has the renderer draw through ANGLE on Vulkan instead of the phone's OpenGL ES driver, which draws the guest's layers wrongly there. Off: the phone's own driver. Other GPUs keep their own driver; without ANGLE's libraries, or when they cannot be loaded, the phone's driver is tried next and SwiftShader after that. One driver for the life of the `:vm` process, as with the GPU and CPU renderers |
| `sensors` | `host` | the guest's motion sensors (sensors.md): `host` reads the phone's accelerometer, gyroscope and compass while the display is shown; `simulated` sends fixed readings (phone lying still, facing north) without touching the phone's sensors and offers all three kinds; `off` passes no `--sensors`, so the guest lists none. The older `true`/`false` values still read: true -> `host`, false -> `off` |
| `microphone` | false | guest apps record from the phone's microphone while they record (audio.md section 4); turning it on asks for the permission, and a refusal saves it off. False, or without the permission: the guest records silence |
| `mixSound` | false | the guest's sound plays beside other apps' and takes no audio focus; false: it pauses the phone's music like a phone app does (audio.md section 4.1) |
| `battery` | `host` | the guest's battery (container-layout.md section 2.3): `host` follows this phone's battery and sends the guest no command; `simulated` shows `batteryLevel` (0-100) and `batteryCharging`; `off` gives the guest no battery. A change reaches a running guest through its BatteryService (`cmd battery` from Android 8.0, `dumpsys battery` before; `off` before 8.0 through the files only) |
| `batteryLevel` | 75 | the simulated battery's charge, 0 to 100 |
| `batteryCharging` | false | the simulated battery is charging |
| `gps` | `off` | the guest's GPS (gps.md): `off` gives no position (as before); `simulated` answers the guest's GNSS HAL with NMEA sentences for the fixed position below, as the emulator's GPS does; `host` sends this phone's location instead (it needs the location permission, which the Settings screen asks for). Unknown values read as `off`; there is no earlier GPS setting, so `true`/`false` read as `off` too. Takes effect at the next start |
| `gpsLat` | 39.9042 | the simulated position's latitude in degrees, -90 to 90 (south negative); out of range or not a number reads as the default |
| `gpsLng` | 116.4074 | the simulated position's longitude in degrees, -180 to 180 (west negative); out of range or not a number reads as the default |
| `gpsAlt` | 43.5 | the simulated position's altitude in metres, -1000 to 20000; out of range or not a number reads as the default |

The name can be changed too. Changes take effect at the next start. The
UI process writes `container.json` directly (write to a temporary file,
then rename) and keeps every other field. A container without the file
(`main` from `nb.py guest setup`) gets one. The supervisor does not read
`container.json`.

The screen (resolution and density, card K8) is chosen here too, from the
same list as at creation, which starts with this phone's own screen
(recommended) when a guest can have it; it is `display` in
`container.json` (display-input.md section 10). An existing virtual
phone's screen is never changed without the user choosing.

## 2. App-wide

The home screen's ⋮ menu: "Phone check" (onboarding.md), "Check for
updates" (release.md section 6), "Licences" and "About Nestbox" (the
version and the project page). There are no app-wide settings yet.

## 3. Log export

"Export logs…" in a virtual phone's settings asks where to save (Android's
file picker, `CreateDocument`), then writes one zip:

| Entry | Content |
|---|---|
| `info.txt` | app version; phone maker, model, Android version, ABIs, kernel; `container.json`; running or not; the phone check's results |
| `log/<name>` | every file in the container's `log/`: `supervisor.log` (the supervisor's stdout and stderr; empty after a run without errors), `kmsg.log` (guest kernel log), `netd.log` |
| `guest-logcat.txt` | `logcat -d -b all -v threadtime` in the guest (below API 21, which lacks `-b all`: `-b main -b system -b radio -b events`); only while it runs |
| `app-logcat.txt` | `logcat -d -v threadtime` as the app, which shows only the app's own processes |

The screen warns that the logs can name the apps and websites used in the
guest. Nothing is sent anywhere; the user shares the file.

## 4. Licences

`assets/licences/index.json` lists every component packaged in the APK:
the app (GPL-3.0-or-later, `LICENSE`), the emugl renderer (Apache-2.0),
the Rust crates linked into the shipped programs (`cargo tree -e
normal,no-proc-macro` for `nb-supervisor`, `nb-loader`, `nb-shim`, with
the licence files from each crate's source), and the Android libraries of
the release classpath (licence names from their POMs). Texts are stored
once each (`<sha1>.txt`). Apache-2.0 libraries get the standard text;
the MIT-licensed Shizuku API gets its own notice from
`tools/licences/Shizuku-API.LICENSE`. `nb.py licences` stops when a new
dependency has no known text.

Regenerate with `python tools/nb.py licences` after changing a dependency.
ROMs are not part of the APK and carry their own licences.

## 5. Tests

- `SettingsTest` (instrumentation): `updateContainer` keeps the other
  fields and creates a missing file; the screen saves only what changed;
  every listed component has a licence text.
- `LogExportTest` (instrumentation, real guest, card K7's exit check):
  boots `main` if needed, exports, and checks the zip holds the
  supervisor's log, the guest kernel log, the guest's logcat (with
  `SystemServer` lines) and the app's log.

## 6. Look (2026-12-01, redone 2026-12-15)

The app follows the phone's dark-mode setting (`NestboxTheme`,
`Theme.kt`): Material 3 in colors made from the logo's teal
(`docs/assets/logo.svg`), the same on every phone; the phone's own
(dynamic) colors are not used, so the app looks like its logo. The window
themes (`Theme.Nestbox`, light in `values/`, dark in `values-night/`,
backgrounds in `colors.xml`) match it, so a window does not flash another
color while it opens. Activities draw edge to edge; their top and bottom
bars keep clear of the system's.

The logo is a vector drawable (`drawable/nestbox_logo.xml`, kept in step
with the SVG). The launcher icon is adaptive (`mipmap-anydpi/ic_launcher`):
the logo's dark tile as background, its box as foreground, and a one-color
outline for themed icons; `ic_launcher_*.xml` are made from the logo
drawable by a script (the box scaled by 0.16 into the 66 dp safe zone).

The home screen has a top bar (logo, name, ⋮ menu, section 2) and two
tabs in a bottom bar:

- **Phones**: a card per virtual phone, the running one first. On the
  left its screen: live while it runs (a tap opens it), as last seen while
  stopped, else a dark screen with its Android version. On the right its
  name, its state (a colored dot: running, starting, stopping, stopped),
  ROM, screen size and storage, any 32-bit note, and Start, or Open and
  Stop, and Stats while it runs (display-input.md section 14). Its ⋮ menu
  has Install app… (running), Settings and Delete (stopped). The running
  phone is grouped first under "Running", in a teal card; the rest under
  "Not running". **New virtual phone** is a floating button, shown while a
  system is installed and no job runs. Without virtual phones the tab
  explains what to do and, without systems, leads to the Systems tab.
- **Systems**: the installed ROMs (with Delete), the release's ROMs to
  download (release.md section 6; "Start here" on 7.1), and Import ROM… and
  Download ROM… for others.

A running job (import, create, delete) shows as a card with its progress
at the top of both tabs, as does a phone-check problem. The screens under
the home screen (a virtual phone's settings, the phone check, the
licences) have a top bar with a back arrow; settings save from the top
bar, grouped as Display, Shared with this phone, Apps and Logs. The phone check's
two status colors (passed, warning) have a lighter variant on dark
(`StatusColors`). The guest's display is always dark: its background is
black.

Each ROM and each virtual phone's card shows the Android robot's head
with the version its system is (`AndroidBadge.kt`; "5.1" for API 22,
`Library.androidVersion`). A card's version comes from the container's
`rom.json`, else its `build.prop`. The robot is drawn in code and
credited (CC BY 3.0) on the Licences screen. The running virtual phone's
card comes first.
