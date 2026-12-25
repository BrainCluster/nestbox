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
waited=0
while ! dumpsys activity activities | grep -q "mFocusedActivity.*launcher3" && [ $waited -lt 60 ]; do
    sleep 1
    waited=$((waited + 1))
done
echo "# launcher after about $waited s more"
check "the launcher is the focused activity" \
    'dumpsys activity activities | grep -q "mFocusedActivity.*com.android.launcher3/.Launcher"'

# Emulated storage without FUSE (sdcardfs mounts become bindings).
check "vold does not wait for FUSE" '[ "$(logcat -d | grep -c "Waiting for FUSE")" -le 5 ]'
check "the sdcard daemon chose sdcardfs" 'logcat -d | grep -q "sdcard.*enabled sdcardfs"'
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
    '[ -d /mnt/runtime/write/emulated ] && [ "$(stat -c %d /mnt/runtime/write/emulated)" != "$(stat -c %d /mnt/runtime/write)" ]'
check "the volume is mounted for the framework" 'sm list-volumes | grep -q "emulated.*mounted"'

# The virtual touch screen.
# The display's size, as the virtual phone sets it (720x1280 for
# `guest setup` containers, the phone's own size for the app's).
set -- $(wm size)
dw=${3%x*}
dh=${3#*x}
inp=$(dumpsys input)
check "the input device is found" 'echo "$inp" | grep -q "1: nestbox-input"'
check "it is a multi-touch screen" \
    'echo "$inp" | grep -q "DeviceType: touchScreen" && echo "$inp" | grep -q "GestureMode: multi-touch"'
check "its x axis covers the display" 'echo "$inp" | grep -q "X: min=0, max=$((dw - 1))"'
check "its y axis covers the display" 'echo "$inp" | grep -q "Y: min=0, max=$((dh - 1))"'
check "its keys use the generic layout" 'logcat -d | grep -q "nestbox-input.*Generic.kl"'

# The display.
check "surfaceflinger reports the mode" 'dumpsys SurfaceFlinger | grep -q "${dw}x${dh}"'
check "the framebuffer device is shared" '[ -c /dev/graphics/fb0 ]'

echo "# system_server starts in the log: $(logcat -d | grep -c 'Entered the Android system server')"
check "no native crash in the log" '[ "$(logcat -d | grep -c "Fatal signal")" = 0 ]'

echo "1..$n"
[ $fails -eq 0 ]
