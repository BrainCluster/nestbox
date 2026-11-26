# Installing apps and sharing files

Status: implemented for M5 (card X2), 2026-11-26.
Code: `app/.../ApkInstaller.kt`, `InstallActivity.kt`, `GuestShell.kt`,
`GuestFiles.kt`, `MainActivity.kt`; `nb-run` (`NB_SHARED_DIR`).

## 1. Installing an APK into the guest

Two ways in, one path:

- **Install app…** on Nestbox's main screen (while the guest runs) opens
  the phone's file picker for APK files.
- **Open with** / **Share** from any file manager or browser download:
  `InstallActivity` takes `ACTION_VIEW` and `ACTION_SEND` for
  `application/vnd.android.package-archive` and shows the result in a
  dialog.

`ApkInstaller.install`:

1. refuses if the guest is not running;
2. copies the file into the container as `/data/local/tmp/nestbox-install-
   <time>.apk`, readable by every guest uid;
3. reads the app's name with the phone's own APK parser (and so rejects
   files that are not APKs before bothering the guest);
4. runs `sh /system/bin/pm install -r -d <file>` in the guest
   (`GuestShell`: `nb-run run` joining the running guest, as guest root);
5. reports `Success`, or pm's failure code translated into a sentence for
   the common cases (needs a newer Android, no code for this processor,
   signature conflict, unreadable APK);
6. deletes the copy.

`pm` is a shell script: programs run through `nb-run` are started by the
loader, which takes native programs only, so the command goes through
`/system/bin/sh`.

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
- Split APKs and app bundles (`.apks`, `.xapk`) are not handled.
- Only one install at a time on the main screen; a second "Open with"
  replaces the dialog of a running one.
