# Card E5 checks that run inside an Android 5.1 guest (Google's emulator
# image): python tools/nb.py guest test e5 --boot 2
# (guest setup --rootfs 22 first). Output is TAP.
#
# Android 5.1's toolbox has no sed, head, printf or pidof: only grep, cat,
# ls, ps, getprop and the framework's commands are used. `ps` shows the
# phone's processes too (the host's /proc), so names are matched whole.

n=0
fails=0
ok() { n=$((n + 1)); echo "ok $n - $1"; }
no() { n=$((n + 1)); fails=$((fails + 1)); echo "not ok $n - $1"; }
check() { if eval "$2" >/dev/null 2>&1; then ok "$1"; else no "$1"; fi; }
# A guest process by its whole name (the last column of ps).
running() { ps | grep -qE " $1\$"; }

t0=$(date +%s)
waited=0
while [ "$(getprop sys.boot_completed)" != 1 ] && [ $waited -lt 240 ]; do
    sleep 1
    waited=$(($(date +%s) - t0))
done
echo "# boot_completed after about $waited s"
check "sys.boot_completed is 1" '[ "$(getprop sys.boot_completed)" = 1 ]'
check "it is Android 5.1" '[ "$(getprop ro.build.version.sdk)" = 22 ]'

waited=0
while ! dumpsys activity activities | grep -q "mFocusedActivity.*launcher" && [ $waited -lt 60 ]; do
    sleep 1
    waited=$((waited + 1))
done
check "the launcher is in front" 'dumpsys activity activities | grep -q "mFocusedActivity.*com.android.launcher"'

# Init loads the SELinux policy itself (no second stage in 5.1), and
# servicemanager asks SELinux before every registration
# (container-layout.md section 2.4).
check "system_server runs" 'running system_server'
check "surfaceflinger runs" 'running /system/bin/surfaceflinger'
check "netd runs" 'running /system/bin/netd'
check "keystore registered its service" 'service check android.security.keystore | grep -q ": found"'
check "activity, package and window services exist" \
    'service check activity | grep -q found && service check package | grep -q found && service check window | grep -q found'
echo "# restarting: $(getprop | grep '^\[init.svc.*\]: \[restarting\]')"
check "no service is restarting" '! getprop | grep -q "^\[init.svc.*\]: \[restarting\]"'
check "the guest's adbd does not run" '! running /sbin/adbd'

# Network (W3 on 5.1): NestboxNet registers it, the framework validates
# it (its lookups use Android 5's dnsproxyd answer format).
check "NestboxNet runs" 'running org.nestbox.guest.net'
waited=0
while ! dumpsys connectivity | grep -q "everValidated{true}" && [ $waited -lt 60 ]; do
    sleep 1
    waited=$((waited + 1))
done
check "the framework validated the network" 'dumpsys connectivity | grep -q "everValidated{true}"'
check "a name resolves from the shell" 'ping -c 1 -W 5 example.org'

# Screen and touch.
# The display's size, as the virtual phone sets it (720x1280 for
# `guest setup` containers, the phone's own size for the app's).
set -- $(wm size)
dw=${3%x*}
dh=${3#*x}
inp=$(dumpsys input)
check "the touch screen is found" 'echo "$inp" | grep -q "nestbox-input"'
check "its x axis covers the display" 'echo "$inp" | grep -q "X: min=0, max=$((dw - 1))"'

# Storage: the image's SD card needs vold and a block device (open in E5).
echo e5 > /sdcard/nb-e5.txt
check "root can write to /sdcard" '[ "$(cat /sdcard/nb-e5.txt)" = e5 ]'
rm /sdcard/nb-e5.txt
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

check "the framework sees external storage mounted" 'dumpsys mount | grep -q "mState=mounted"'

log=$(logcat -d)
echo "# system_server starts in the log: $(echo "$log" | grep -c 'Entered the Android system server')"
check "system_server started once" '[ "$(echo "$log" | grep -c "Entered the Android system server")" = 1 ]'
check "no native crash in the log" '[ "$(echo "$log" | grep -c "Fatal signal")" = 0 ]'
check "no Java crash in the log" '[ "$(echo "$log" | grep -c "FATAL EXCEPTION")" = 0 ]'

check "USB debugging is off" '[ "$(settings get global adb_enabled)" != 1 ]'

echo "1..$n"
[ $fails -eq 0 ]
