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
| `sensors` | true | the guest has the phone's accelerometer, gyroscope and compass, with readings while its display is shown (sensors.md); false: VmService does not pass `--sensors` and the guest lists no motion sensors |
| `microphone` | false | guest apps record from the phone's microphone while they record (audio.md section 4); turning it on asks for the permission, and a refusal saves it off. False, or without the permission: the guest records silence |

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

The home screen's "Phone check" (onboarding.md) and "Licences". There are
no app-wide settings yet.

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

## 6. Look (2026-12-01)

The app follows the phone's dark-mode setting (`NestboxTheme`,
`Theme.kt`): Material 3 in the phone's own colors from Android 12
(dynamic color), Material's default light or dark scheme before. The
window themes (`Theme.Nestbox`, light in `values/`, dark in
`values-night/`, with dark bar icons in the light one) match it, so a
window does not flash the other color while it opens. The phone check's
two status colors (passed, warning) have a lighter variant on dark
(`StatusColors`). The guest's display is always dark: its background is
black.

Each ROM and each virtual phone's card shows the Android robot's head
with the version its system is (`AndroidBadge.kt`; "5.1" for API 22,
`Library.androidVersion`). A card's version comes from the container's
`rom.json`, else its `build.prop`. The robot is drawn in code and
credited (CC BY 3.0) on the Licences screen. The running virtual phone's
card comes first.
