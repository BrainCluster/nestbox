# M4 checks that run inside the guest: display, input device, storage.
# (python tools/nb.py guest test m4 --boot 2). Output is TAP.
# The checks that need input from outside are in `nb.py guest uitest`.

n=0
fails=0
ok() { n=$((n + 1)); echo "ok $n - $1"; }
no() { n=$((n + 1)); fails=$((fails + 1)); echo "not ok $n - $1"; }
check() { if eval "$2" >/dev/null 2>&1; then ok "$1"; else no "$1"; fi; }

t0=$(date +%s)
waited=0
while [ "$(getprop sys.boot_completed)" != 1 ] && [ $waited -lt 120 ]; do
    sleep 1
    waited=$(($(date +%s) - t0))
done
check "sys.boot_completed is 1" '[ "$(getprop sys.boot_completed)" = 1 ]'

# The user is unlocked and the real home screen replaces the placeholder.
# This needs emulated storage: unlocking waits for vold to mount it.
# Android 8 and later name the focused activity otherwise.
front='(mFocusedActivity|ResumedActivity)'
waited=0
while ! dumpsys activity activities | grep -qE "$front.*launcher3" && [ $waited -lt 60 ]; do
    sleep 1
    waited=$((waited + 1))
done
echo "# launcher after about $waited s more"
check "the launcher is the focused activity" \
    'dumpsys activity activities | grep -qE "$front.*com.android.launcher3/.*Launcher"'

# Emulated storage without FUSE (sdcardfs mounts become bindings).
check "vold does not wait for FUSE" '[ "$(logcat -d | grep -c "Waiting for FUSE")" -le 5 ]'
# Android 11 and later have FUSE there always; Nestbox answers for it
# (syscalls.md section 16.2).
if [ "$(getprop ro.build.version.sdk)" -ge 30 ]; then
    top=/mnt/user/0
    # The launcher does not wait for it: it is there a few seconds later.
    waited=0
    while ! dumpsys mount | grep -q "type=EMULATED.*state=MOUNTED" && [ $waited -lt 30 ]; do
        sleep 1
        waited=$((waited + 1))
    done
    echo "# emulated storage after about $waited s more"
    check "vold mounted the emulated FUSE volume" 'dumpsys mount | grep -q "type=EMULATED.*state=MOUNTED"'
else
    top=/mnt/runtime/write
    check "the sdcard daemon chose sdcardfs" 'logcat -d | grep -q "sdcard.*enabled sdcardfs"'
fi
check "/sdcard is a directory" '[ -d /sdcard/ ]'
echo m4 > /sdcard/nb-m4.txt
check "a file written to /sdcard appears in /data/media/0" '[ "$(cat /data/media/0/nb-m4.txt)" = m4 ]'
check "and in /storage/emulated/0" '[ "$(cat /storage/emulated/0/nb-m4.txt)" = m4 ]'
rm -f /sdcard/nb-m4.txt
# A phone's card takes no notice of upper and lower case (paths.md 5a).
rm -r /sdcard/Nb-Case 2>/dev/null
mkdir /sdcard/Nb-Case
echo one > /sdcard/Nb-Case/File.txt
check "/sdcard ignores the case of names" '[ "$(cat /sdcard/nb-CASE/file.TXT)" = one ]'
echo two > /sdcard/nb-case/FILE.txt
check "and keeps one file, under its first name" '[ "$(ls /sdcard/Nb-Case)" = File.txt ] && [ "$(cat /sdcard/Nb-Case/File.txt)" = two ]'
mv /sdcard/Nb-Case/File.txt /sdcard/Nb-Case/file.txt
check "a file can be renamed to another case" '[ "$(ls /sdcard/Nb-Case)" = file.txt ]'
check "a name that is not there is not found" '! ls /sdcard/Nb-Case/other.txt || ls /sdcard/Nb-Case/other.txt 2>&1 | grep -q "No such file"'
rm -r /sdcard/Nb-Case
echo one > /data/local/tmp/Nb-Case
check "other directories tell them apart" '[ "$(cat /data/local/tmp/nb-case 2>/dev/null)" != one ]'
rm /data/local/tmp/Nb-Case
check "a mount point is a directory on its own device" \
    '[ -d $top/emulated ] && [ "$(stat -c %d $top/emulated)" != "$(stat -c %d $top)" ]'
check "the volume is mounted for the framework" 'sm list-volumes | grep -q "emulated.*mounted"'
# Android 11 and later: the media library hears of files written by path
# (NestboxNet's MediaWatch, network.md section 6).
if [ "$(getprop ro.build.version.sdk)" -ge 30 ]; then
    listed() { content query --uri content://media/external/file --projection _data | grep -q "/$1\$"; }
    # settles FILE yes|no: waits until the library has it, or no longer.
    settles() {
        tries=0
        while [ $tries -lt 15 ]; do
            if listed "$1"; then [ $2 = yes ] && return 0; else [ $2 = no ] && return 0; fi
            sleep 1
            tries=$((tries + 1))
        done
        return 1
    }
    waited=0
    while ! logcat -d | grep -q "NestboxNet.*watching shared storage" && [ $waited -lt 30 ]; do
        sleep 1
        waited=$((waited + 1))
    done
    mkdir -p /sdcard/Nb-Media/in
    echo m4 > /sdcard/Nb-Media/in/nb-one.txt
    check "the media library lists a file written by path" 'settles nb-one.txt yes'
    mv /sdcard/Nb-Media/in/nb-one.txt /sdcard/Nb-Media/nb-two.txt
    check "and follows it when it is renamed" 'settles nb-two.txt yes && settles nb-one.txt no'
    rm -r /sdcard/Nb-Media
    check "and drops it when it is deleted" 'settles nb-two.txt no'
fi

# The virtual touch screen.
# The display's size, as the virtual phone sets it (720x1280 for
# `guest setup` containers, the phone's own size for the app's).
set -- $(wm size)
dw=${3%x*}
dh=${3#*x}
inp=$(dumpsys input)
check "the input device is found" 'echo "$inp" | grep -q "1: nestbox-input"'
check "it is a multi-touch screen" \
    'echo "$inp" | grep -qi "DeviceType: touch_\{0,1\}Screen" && echo "$inp" | grep -qE "GestureMode: multi-touch|TOUCH_MT"'
check "its x axis covers the display" 'echo "$inp" | grep -q "X: min=0, max=$((dw - 1))"'
check "its y axis covers the display" 'echo "$inp" | grep -q "Y: min=0, max=$((dh - 1))"'
check "its keys use the generic layout" 'logcat -d | grep -q "nestbox-input.*Generic.kl" || echo "$inp" | grep -A 12 "1: nestbox-input" | grep -q Generic.kl'

# The display.
check "surfaceflinger reports the mode" 'dumpsys SurfaceFlinger | grep -q "${dw}x${dh}"'
check "the framebuffer device is shared" '[ -c /dev/graphics/fb0 ]'

# Some apps do not run with it.
check "USB debugging is off" '[ "$(settings get global adb_enabled)" != 1 ]'
# Turned on, as SdkSetup does at a new guest's first boot: system_server then
# starts adbd, and from Android 11 on it crashed when it could not (0.7.2).
if [ "$(getprop ro.build.version.sdk)" -ge 30 ]; then
    ss=$(pidof system_server)
    settings put global adb_enabled 1
    sleep 4
    check "turning USB debugging on does not crash Android" \
        '[ -n "$ss" ] && [ "$(pidof system_server)" = "$ss" ]'
    check "it stays on once the first boot is over" '[ "$(settings get global adb_enabled)" = 1 ]'
    settings put global adb_enabled 0
fi

# No camera: an app that asks for a photo hears that it was cancelled
# (NestboxDisplay's NoCameraActivity), where the Camera app crashed.
if [ "$(getprop ro.build.version.sdk)" -ge 21 ]; then
    am start -a android.media.action.IMAGE_CAPTURE > /dev/null 2>&1
    sleep 2
    check "a photo is answered without a camera" \
        'logcat -d | grep -q "IMAGE_CAPTURE.*NoCameraActivity" && ! pm list packages | grep -q camera2'
    # Android 11's camera provider waited in a tight loop for the host's
    # list of cameras (nb-supervisor's gfpipe).
    check "the camera service knows of no cameras" \
        'dumpsys media.camera | grep -q "Number of camera devices: 0"'
fi

# A web page: a red one full of dots. Its process used to crash
# (syscalls.md 14.3), then its tiles were black (renderer, client images).
if [ "$(getprop ro.build.version.sdk)" -ge 30 ]; then
    dots=.
    for i in 1 2 3 4 5 6 7 8 9 10 11; do dots="$dots%20$dots"; done
    am start -n org.chromium.webview_shell/.WebViewBrowserActivity \
        -d "data:text/html,<body%20bgcolor=red>$dots</body>" > /dev/null
    # Red pixels of 9 in the upper half of the page.
    reds() {
        screencap /data/local/tmp/m4.raw
        for y in 4 5 6; do
            for x in 1 3 5; do
                dd if=/data/local/tmp/m4.raw bs=4 count=1 \
                    skip=$((4 + dh * y / 16 * dw + dw * x / 16)) 2>/dev/null | od -An -tx1
            done
        done | grep -c "ff 00 00 ff"
    }
    red=0
    for i in 1 2 3 4 5 6 7 8 9 10; do
        sleep 1
        # Android 14 first says that the app was made for an older version.
        dumpsys window | grep -q "mCurrentFocus.*DeprecatedTargetSdk" && input keyevent 4
        red=$(reds)
        [ $red -ge 6 ] && break
    done
    echo "# red pixels: $red of 9"
    check "a web page is drawn" '[ $red -ge 6 ]'
    am force-stop org.chromium.webview_shell
    rm -f /data/local/tmp/m4.raw
fi

echo "# system_server starts in the log: $(logcat -d | grep -c 'Entered the Android system server')"
check "no native crash in the log" '[ "$(logcat -d | grep -c "Fatal signal")" = 0 ]'

echo "1..$n"
[ $fails -eq 0 ]
