# Card E9 checks that run inside an Android 9 guest (Google's emulator
# image): python tools/nb.py guest test e9 --boot 2 --gpu
# (guest setup --rootfs 28 first; the image needs GPU mode). Output is TAP.

n=0
fails=0
ok() { n=$((n + 1)); echo "ok $n - $1"; }
no() { n=$((n + 1)); fails=$((fails + 1)); echo "not ok $n - $1"; }
check() { if eval "$2" >/dev/null 2>&1; then ok "$1"; else no "$1"; fi; }

t0=$(date +%s)
waited=0
while [ "$(getprop sys.boot_completed)" != 1 ] && [ $waited -lt 180 ]; do
    sleep 1
    waited=$(($(date +%s) - t0))
done
echo "# boot_completed after about $waited s"
check "sys.boot_completed is 1" '[ "$(getprop sys.boot_completed)" = 1 ]'
check "it is Android 9" '[ "$(getprop ro.build.version.sdk)" = 28 ]'

waited=0
while ! dumpsys activity activities | grep -q "mResumedActivity.*launcher3" && [ $waited -lt 60 ]; do
    sleep 1
    waited=$((waited + 1))
done
check "the launcher is the resumed activity" \
    'dumpsys activity activities | grep -q "mResumedActivity.*com.android.launcher3/.Launcher"'

# Binder contexts (card B11) and the services on them.
check "hwservicemanager runs" 'pidof hwservicemanager'
check "vndservicemanager runs" 'pidof vndservicemanager'
check "the allocator HAL is registered on hwbinder" \
    'lshal -i 2>/dev/null | grep -q "android.hardware.graphics.allocator@2.0::IAllocator/default"'
check "the composer HAL is registered on hwbinder" \
    'lshal -i 2>/dev/null | grep -q "android.hardware.graphics.composer@2.1::IComposer/default"'
check "activity, package and window services exist" \
    'service check activity | grep -q found && service check package | grep -q found && service check window | grep -q found'
check "netd serves INetd" 'pidof netd && service check netd | grep -q ": found"'

# The kernel the image asks for (container-layout.md section 2.2).
check "uname shows the matrix's kernel" '[ "$(uname -r)" = 4.14.42 ]'
check "/proc/config.gz has the binder devices" \
    'grep -q "^CONFIG_ANDROID_BINDER_DEVICES=\"binder,hwbinder,vndbinder\"" /proc/config.gz'
check "the vendor interface is compatible" '! logcat -d | grep -q "Vendor interface is incompatible"'

# The profile's properties.
check "Codec2 is off" '[ "$(getprop debug.stagefright.ccodec)" = 0 ]'
check "the guest's adbd does not run" '! pidof adbd'

# Init's PATH of Android 8 and later: a plain sh is the system's, which keeps
# PATH (the vendor's replaces it with its own directories).
check "a plain sh keeps PATH" '[ "$(sh -c "echo \$PATH")" = "$PATH" ]'
check "pm works from a shell" 'sh /system/bin/pm list packages android | grep -q "^package:android$"'

# Sound: Nestbox's own HAL in its ROM (/dev/nbpcm), else the emulator
# image's /dev/eac HAL in place of its ALSA one.
check "the audio HAL is Nestbox's or the /dev/eac one" \
    'grep -qE "audio.primary.(nbox|goldfish_legacy).so" /proc/$(pidof android.hardware.audio@2.0-service)/maps'
check "the mixer has an output" 'dumpsys media.audio_flinger | grep -q "Output thread"'

# Storage.
check "/sdcard is a directory" '[ -d /sdcard/ ]'
echo e9 > /sdcard/nb-e9.txt
check "a file written to /sdcard appears in /data/media/0" '[ "$(cat /data/media/0/nb-e9.txt)" = e9 ]'
rm -f /sdcard/nb-e9.txt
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

check "the volume is mounted for the framework" 'sm list-volumes | grep -q "emulated.*mounted"'
sm list-volumes | sed "s/^/# volume: /"

# Screen and touch.
# The display's size, as the virtual phone sets it (720x1280 for
# `guest setup` containers, the phone's own size for the app's).
set -- $(wm size)
dw=${3%x*}
dh=${3#*x}
inp=$(dumpsys input)
check "the touch screen is found" 'echo "$inp" | grep -q "nestbox-input"'
check "its x axis covers the display" 'echo "$inp" | grep -q "X: min=0, max=$((dw - 1))"'
check "surfaceflinger reports the mode" 'dumpsys SurfaceFlinger | grep -q "${dw}x${dh}"'

# The battery (container-layout.md section 2.3): the phone's, on mains
# power, so the screen stays on.
bat=$(dumpsys battery)
check "the battery is present" 'echo "$bat" | grep -q "present: true"'
check "the guest is on mains power" 'echo "$bat" | grep -q "AC powered: true"'
check "the screen stays on while plugged in" \
    '[ "$(settings get global stay_on_while_plugged_in)" != 0 ]'

# Services that keep failing (init restarts them), such as a HAL without
# its module.
echo "# restarting: $(getprop | grep '^\[init.svc.*\]: \[restarting\]' | tr '\n' ' ')"
check "no service is restarting" '! getprop | grep -q "^\[init.svc.*\]: \[restarting\]"'

echo "# system_server starts in the log: $(logcat -d | grep -c 'Entered the Android system server')"
check "system_server started once" '[ "$(logcat -d | grep -c "Entered the Android system server")" = 1 ]'
check "no native crash in the log" '[ "$(logcat -d | grep -c "Fatal signal")" = 0 ]'
check "no Java crash in the log" '[ "$(logcat -d -b crash | grep -c "FATAL EXCEPTION")" = 0 ]'
logcat -d -b crash | grep -E "FATAL EXCEPTION|Process:|Exception:|Error:|Caused by" | head -30 | sed "s/^/# /"
# The whole log stays in the container for a look after the guest stops
# (<container>/root/data/nb-e9-*.txt).
if logcat -d -b crash | grep -q "FATAL EXCEPTION"; then
    logcat -d -b crash > /data/nb-e9-crash.txt
    logcat -d -b all > /data/nb-e9-log.txt
fi

echo "1..$n"
[ $fails -eq 0 ]
