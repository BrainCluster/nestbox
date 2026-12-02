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

## 5. Tests

- `DeviceChecksTest` (build machine): every threshold, unknown versus
  unset, the commands per Android version, parsing.
- `ChecksScreenTest` (instrumentation): each check shown passing and
  failing; the root, Shizuku, adb-copy and battery buttons reach
  `ChecksActions`.
- `DeviceProbeTest` (instrumentation): reads the real phone and changes
  nothing.
- `HomeScreenTest.aCheckProblemIsShown`.
