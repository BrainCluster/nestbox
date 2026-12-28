# Phone check (onboarding)

Status: accepted for M5 (card K6), 2026-11-26.
Code: `app/.../DeviceChecks.kt` (rules), `DeviceProbe.kt` (facts),
`PrivilegedShell.kt` (root and Shizuku), `ChecksScreen.kt`,
`ChecksActivity.kt`.

## 1. When it shows

- On the app's first start, before the home screen. "Continue" marks it
  seen (shared preferences `device-checks`, key `seen`).
- From the home screen's "Phone check" button at any time.
- The home screen re-checks on every resume, with the app's own rights
  only, and names the first failing check with a "Fix…" button.

A failing check does not block anything; the user is told what will not
work.

## 2. Checks

| Check | Pass | Warn | Fail | Fix |
|---|---|---|---|---|
| ABI | `arm64-v8a` offered | | otherwise | none |
| Page size | 4096 bytes | | otherwise (16 KB hosts: card P11) | none |
| Free storage (`filesDir`) | ≥ 4 GiB | 1–4 GiB | < 1 GiB | none |
| Phantom-process limit | Android ≤ 11, or limit ≥ 256, or child process restrictions off | | limit < 256 (unset means 32) | root, Shizuku, or adb commands |
| Battery optimisation | app exempt | not exempt | | the system's exemption dialog |

32-bit ABIs are not required: the Android 7.1 guest image is 64-bit only,
and on 64-bit-only phones `nb-a32` runs the 32-bit code of other systems
(arm32-translation.md, card Y7). The ABI check passes there and says that
32-bit code runs translated, slower.
Spike S4 explains the phantom-process limit: a guest has 40 to 80
processes, and the limit counts every app's.

When the limit cannot be read, the check is **not known**, which does not
count as a failure. The user can read it with root or Shizuku.

## 3. Reading the limit

1. With the app's rights: `DeviceConfig.getProperty("activity_manager",
   "max_phantom_processes")` by reflection. Android 17 allows it. A null
   answer counts as no answer, because an unset value and a hidden one
   look the same.
2. Otherwise the last value read with root or Shizuku (shared
   preferences).
3. Otherwise not known.

With root or Shizuku, `device_config get activity_manager
max_phantom_processes; settings get global
settings_enable_monitor_phantom_procs`.

## 4. Fixing the limit

Only when the user taps "Fix with root" or "Fix with Shizuku":

```
device_config set_sync_disabled_for_tests persistent
device_config put activity_manager max_phantom_processes 2147483647
settings put global settings_enable_monitor_phantom_procs false   # Android 14+
```

The first line stops a server config sync from undoing the second. The
fix only ever raises the limit. The same lines are shown as `adb shell`
commands, with a copy button, for phones without root or Shizuku.

- **Root**: `su -c`. Offered when a `su` binary exists; the root manager
  asks the user on first use.
- **Shizuku**: a Shizuku user service (`ShizukuShellService`, AIDL
  `IPrivilegedShell`) runs `sh -c` as the `shell` user. Offered when the
  Shizuku app is installed. If it is not running, the app says so and
  opens it. Shizuku's permission is asked for on the first tap. The
  service ends after each use.
- **Wireless debugging** (Android 12+): only the background-process-limit
  card has a "… with Wireless debugging" button. Its dialog first says
  what the fix does: Nestbox gets shell access to the phone for a moment
  and runs only the same `DeviceChecks.phantomCommands` as root and
  Shizuku, then deletes its ADB key. The user turns Wireless debugging on,
  taps "Pair device with pairing code", and types the 6-digit code in the
  dialog or the notification. `PairingService` (a special-use foreground
  service) runs only while this dialog is open: it is cancelled when the
  check screen is left, and gives up after 5 minutes. It discovers the
  pairing port with mDNS (`AdbMdns`) and pairs over TLS with a fresh
  in-memory RSA key and self-signed certificate (`NestboxAdb`). Nothing
  reads those settings back without root or Shizuku; the values are
  remembered in `device-checks` as `DeviceProbe.readPrivileged` does.
  After the fix the dialog says to turn Wireless debugging off and forget
  the pairing. A refused change mentions the HyperOS "USB debugging
  (Security settings)" switch.

  Cancel, leaving the check screen and the notification's Cancel cancel
  the attempt's job as well as the service, close its ADB connection so
  blocked socket calls return, and check for cancellation before each
  command. After a successful pairing a failed connection or command
  starts discovery again: the dialog keeps the failure message while
  discovery runs, then switches to the new pairing screen so its code can
  be entered without reopening the dialog. The five-minute limit looks at
  `ProcessLimit.state`, not a
  per-service flag: a code from the dialog and a code from the
  notification both count as an attempt, and a failed attempt can time
  out again.

  On the Samsung SM-F926N (Android 14), turning Wireless debugging off
  after "Pairing succeeded" made connect time out. The notification
  said "Could not finish setup" with "Timed out while trying to find a
  valid host address and port", and still said so two seconds later
  instead of returning to "Looking for the pairing screen".

The wireless-debugging libraries are pinned, not fetched from JitPack:

- `third_party/libadb` — libadb-android 3.1.1 (tag `3.1.1`, commit
  `c849886ebc6d48e7b46d967e78a6bb65c90c3b74`), from the pinned source.
  GPL-3.0-or-later OR Apache-2.0; Nestbox uses Apache-2.0.
- `third_party/spake2` — spake2-android 2.2.1 from spake2-java tag
  `2.2.1` (commit `7615ddd680b990e14513ebb66eac4cb0dbf82464`); LGPL-3.0.
  It includes the spake2-c submodule at `0d15933…`.
- `androidx.annotation:annotation:1.9.1` — Apache-2.0.
- `org.bouncycastle:bcprov-jdk15to18:1.81`, `bcutil-jdk15to18:1.81` and
  `bcpkix-jdk15to18:1.81` — Bouncy Castle Licence. `bcpkix` makes the
  self-signed certificate instead of the GPLv2 `sun-security-android`
  that the first prototype used.
- `org.conscrypt:conscrypt-android:2.5.3` — Apache-2.0; TLS 1.3.

libadb pulls `androidx.annotation` 1.9.1, `bcprov` 1.81 and spake2;
spake2 pulls `androidx.annotation`; `bcpkix` pulls `bcutil` 1.81 and
`bcprov` 1.81; Conscrypt has no dependencies.

These were checked with the dependency report and a debug build against
main (`d9e15f8`): the APK grows from 60.8 MB to 69.9 MB (+9.1 MB) —
about 7.0 MB dex, 2.3 MB native libraries (`libconscrypt_jni.so` 2.1 MB,
`libspake2.so` 0.15 MB) and 1.4 MB BouncyCastle resources.

## 5. Tests

- `DeviceChecksTest` (build machine): every threshold, unknown versus
  unset, the commands per Android version, parsing.
- `ChecksScreenTest` (instrumentation): each check shown passing and
  failing; the root, Shizuku, wireless-debugging, adb-copy and battery
  buttons reach `ChecksActions`.
- `DeviceProbeTest` (instrumentation): reads the real phone and changes
  nothing.
- `HomeScreenTest.aCheckProblemIsShown`.
