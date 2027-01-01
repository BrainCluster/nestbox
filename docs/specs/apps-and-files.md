# Installing apps and sharing files

Status: implemented for M5 (card X2), 2026-11-26.
Code: `app/.../ApkInstaller.kt`, `ApkCheck.kt`, `GuestCrashes.kt`, `InstallActivity.kt`, `GuestShell.kt`,
`GuestFiles.kt`, `MainActivity.kt`; `nb-run` (`NB_SHARED_DIR`).

## 1. Installing an APK into the guest

Two ways in, one path:

- **Install app…** on Nestbox's main screen or in the menu inside the
  virtual phone (while the guest runs) opens the phone's file picker for
  APK files. In the virtual phone a failure shows in a dialog
  (`InstallFailedDialog`), success in a toast.
- **Open with** / **Share** from any file manager or browser download:
  `InstallActivity` takes `ACTION_VIEW` and `ACTION_SEND` for
  `application/vnd.android.package-archive` and shows the result in a
  dialog.

`ApkInstaller.install`:

1. refuses if the guest is not running;
2. copies the file into the container as `/data/local/tmp/nestbox-install-
   <time>.apk`, readable by every guest uid;
3. reads the app's name with the phone's own APK parser, and checks it
   against the guest's system before bothering the guest (section 1.1);
4. runs `sh /system/bin/pm install -r -d [-t] -f <file>` in the guest
   (`GuestShell`: `nb-run run` joining the running guest, as guest root);
   `-t` only for test builds (`FLAG_TEST_ONLY`, Android Studio's "Run");
   `-f` (internal storage) always: an app with
   `installLocation="preferExternal"` otherwise fails with
   `INSTALL_FAILED_CONTAINER_ERROR` (Glow Hockey on 4.4 and 5.1;
   `ApkCheck.pmFlags`). Should a pm refuse the option ("Unknown option"),
   the install is tried again without it;
5. reports success when a line of pm's output ends in `Success` (Android
   11 and newer print SELinux noise, "Unknown class file", on the same
   line), else pm's failure code in a sentence (section 1.2);
6. deletes the copy.

Every failure is logged as `install failed: <reason>`.

### 1.1 Checks before the install

`ApkCheck.problem` compares the APK with the running virtual phone's
system. The system's facts come from its `build.prop`
(`ro.build.version.sdk`, `ro.product.cpu.abilist`, or under
`ro.system.` from Android 12, else `abi`/`abi2`), falling back to the
container's `rom.json`. The first problem found is the answer:

| Problem | Seen from |
|---|---|
| Needs a newer Android | `minSdkVersion` > the system's API |
| No code for this system's processor: 32-bit only on Android 11 to 13 (64-bit only), 64-bit only on 4.4, x86 only anywhere | `lib/<abi>/*.so` in the APK against the system's ABI list (`armeabi` added where `armeabi-v7a` runs) |
| Signed with v2 or later only, which Android before 7.0 cannot check | no `META-INF/*.RSA`/`.DSA`/`.EC` and a system below API 24 |

Android 14 refuses apps made for versions before 6.0
(`INSTALL_FAILED_DEPRECATED_SDK_VERSION`). They run, so its `pm` gets
`--bypass-low-target-sdk-block`. The package installer inside the guest
still refuses them; that needs a change in the ROM.

Files the phone's parser refuses are told apart (`ApkCheck.notAnApp`): not
a zip; an app bundle (`.apks`, `.xapk`, `.apkm`: APK files inside, no
manifest); a zip without a manifest; a damaged APK.

A problem comes with a hint where the app would go
(`ApkCheck.hint`): the user's other virtual phones that pass the same
checks, by name; else installed systems to make one from; else catalog
systems to get on the Systems tab (`RomCatalog.Entry.abis`: 4.4 32-bit,
11 to 13 64-bit only).

### 1.2 The guest's failure codes

`ApkCheck.pmFailure` turns pm's `Failure [CODE: detail]` into a sentence
for: older/newer SDK, deprecated SDK, no matching ABIs, storage,
signatures (missing, inconsistent, a different signer installed, a
shared user with a system app), downgrades, conflicting providers and
permissions, missing shared libraries (named; Google ones said to be
missing from Nestbox's systems), missing features, missing splits,
test-only builds, unreadable manifests, dexopt, verification, user
restrictions, uid changes and internal errors. Unknown codes show as
they are. Without a code: no answer, a timeout, or a package manager
that is not up yet ("still starting").

`pm` is a shell script: programs run through `nb-run` are started by the
loader, which takes native programs only, so the command goes through
`/system/bin/sh`.

### 1.3 Apps that close because they do not fit the system

An app can install and still not run: its manifest claims an Android
version it does not really support (Glow Hockey, Unity 2020.3: "minAPI19",
but its startup class uses `android.view.PixelCopy` from Android 7.0, and
Dalvik on 4.4 rejects the class with a `VerifyError`). Users take that for
a Nestbox bug.

`GuestCrashes` (in the `:vm` process, from boot to stop) reads the guest's
`logcat -v time AndroidRuntime:E dalvikvm:I *:S`, after a first line with
the guest's clock: Android 4.4's logcat has no `-T`, so older lines are
skipped by their time (the guest's time zone may differ from the phone's).
A crash report (`FATAL EXCEPTION`, `Process:`) is explained only when its
cause is plain:

| Kind | Seen from |
|---|---|
| Needs a newer Android | `NoSuchMethodError`, `NoSuchFieldError`, `NoClassDefFoundError`, `ClassNotFoundException` naming an `android.`, `java.`, `javax.` or `dalvik.` class; Dalvik's `VerifyError`, with the Android class Dalvik failed to resolve just before for that pid |
| Needs an older Android | the same for `org.apache.http.` (dropped in 6.0) |
| Needs Google Play services | the same for `com.google.android.gms.`; `GooglePlayServicesNotAvailableException` |

Only for apps the user installed (an APK under the guest's `/data/app`, in
any Android's layout): a built-in app's crash may be Nestbox's, and so may
native crashes, which are never explained. At most one message per app and
minute.

The message is a toast (two lines: Android 12 and newer cut the rest)
and a notification with the missing class and, for a newer Android, the
user's virtual phones or systems that would run it (`ApkCheck.hint` with
the app's minimum raised above the current system).

## 2. The shared folder

The guest's `/sdcard/Shared` is the phone's
`Android/data/org.nestbox.app/files/Shared`, which the phone's file
manager and a PC over USB can reach.

- `GuestFiles` makes `/data/media/0/Shared` in the container a symlink to
  that phone directory (an absolute host path, which the kernel follows).
- `nb-run` adds an identity binding for the directory (guest path = phone
  path), from `NB_SHARED_DIR` in its environment. Without it the shim maps
  phone paths it gets back from the kernel (current directory, link
  targets) into the container, where they do not exist: `cd` into the
  folder and relative paths there failed.

Every launcher of `nb-run` sets the variable (`GuestShell.environment`):
`VmService`, the installer, and the debug test runner.

Files there belong to the app's uid on the phone; in the guest they show
as root's, mode 0660 for files. Guest apps reach them like other
`/sdcard` files.

## 3. Tests

`python tools/nb.py guest installtest` against a running guest (either
rendering mode): builds `testapps/hello` if needed, uninstalls it from the
guest, puts it in the shared folder, sends `InstallActivity` the same
`ACTION_VIEW` a file manager would, and checks that the install reports
success, the guest lists and starts the app, and files pass both ways
through `/sdcard/Shared`.

Not automated: the main screen's file picker, which needs the phone
unlocked and someone to pick a file.

## 4. Not done

- No uninstall from the phone side, no list of guest apps in Nestbox.
- Split APKs and app bundles (`.apks`, `.xapk`) are not installed, only
  recognised and explained.
- Only one install at a time on the main screen; a second "Open with"
  replaces the dialog of a running one.
