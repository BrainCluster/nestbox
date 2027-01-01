# Card E4 checks that run inside an Android 4.4 guest, Google's emulator
# image or Nestbox's own ROM: python tools/nb.py guest test e4 --boot 2
# (guest setup --rootfs 19, or nbox-19, first). Output is TAP.
#
# Android 4.4's toolbox is smaller still than 5.1's: only grep, cat, ls,
# ps, getprop and the framework's commands are used. `ps` shows the
# phone's processes too (the host's /proc), so names are matched whole.

n=0
fails=0
ok() { n=$((n + 1)); echo "ok $n - $1"; }
no() { n=$((n + 1)); fails=$((fails + 1)); echo "not ok $n - $1"; }
check() { if eval "$2" >/dev/null 2>&1; then ok "$1"; else no "$1"; fi; }
# A guest process by its whole name (the last column of ps).
running() { ps | grep -qE " $1\$"; }

waited=0
while [ "$(getprop sys.boot_completed)" != 1 ] && [ $waited -lt 240 ]; do
    sleep 1
    waited=$((waited + 1))
done
echo "# boot_completed after about $waited s"
check "sys.boot_completed is 1" '[ "$(getprop sys.boot_completed)" = 1 ]'
check "it is Android 4.4" '[ "$(getprop ro.build.version.sdk)" = 19 ]'
check "Dalvik is the runtime" '[ "$(getprop persist.sys.dalvik.vm.lib)" != libart.so ]'

waited=0
while ! dumpsys activity activities | grep -q "mFocusedActivity.*launcher" && [ $waited -lt 60 ]; do
    sleep 1
    waited=$((waited + 1))
done
check "the launcher is in front" 'dumpsys activity activities | grep -q "mFocusedActivity.*launcher"'

check "system_server runs" 'running system_server'
check "surfaceflinger runs" 'running /system/bin/surfaceflinger'
check "servicemanager runs" 'running /system/bin/servicemanager'
# Binder protocol 7 (narrow structures) end to end: services registered
# by native and Java processes answer.
check "activity, package and window services exist" \
    'service check activity | grep -q found && service check package | grep -q found && service check window | grep -q found'
check "media.player is registered" 'service check media.player | grep -q found'
echo "# restarting: $(getprop | grep '^\[init.svc.*\]: \[restarting\]')"
check "no service is restarting" '! getprop | grep -q "^\[init.svc.*\]: \[restarting\]"'
check "the guest's adbd does not run" '! running /sbin/adbd'

# Google's image: one CPU (the uniprocessor profile). Nestbox's own ROM
# is built for several and finds its network through the Ethernet tracker,
# which apps see as Wi-Fi (rom-build.md section 10).
if [ "$(getprop ro.product.brand)" = Nestbox ]; then
    echo "# Nestbox's own ROM"
    check "it runs on several CPUs" \
        'grep Cpus_allowed_list /proc/self/status | grep -qE "[-,]"'
    waited=0
    while ! dumpsys connectivity | grep -q "Active network: WIFI" && [ $waited -lt 30 ]; do
        sleep 1
        waited=$((waited + 1))
    done
    check "the framework's active network is Wi-Fi" \
        'dumpsys connectivity | grep -q "Active network: WIFI"'
    check "eth0 has Nestbox's address" \
        'dumpsys connectivity | grep "InterfaceName: eth0" | grep -q "10.0.2.15/24"'
else
    echo "# Google's emulator image"
    check "this shell runs on one CPU" \
        '! grep Cpus_allowed_list /proc/self/status | grep -qE "[-,]"'
fi
check "a name resolves from the shell" 'ping -c 1 -W 5 example.org'

# Screen and touch.
inp=$(dumpsys input)
check "the touch screen is found" 'echo "$inp" | grep -q "nestbox-input"'

# The /dev/log logger (Nestbox emulates it): logcat reads what the
# framework wrote, with the writer's pid on each entry.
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

log=$(logcat -d -v process)
check "logcat reads the boot's log" 'echo "$log" | grep -q "Entered the Android system server"'
sspid=$(ps | grep -E " system_server\$" | while read u p rest; do echo $p; done)
echo "# system_server pid $sspid"
check "system_server's entries carry its pid" 'echo "$log" | grep "ActivityManager" | grep -qE "\( *$sspid\)"'
log -t nb-e4 hello-e4
check "a new entry can be written and read back" 'logcat -d -s nb-e4 | grep -q hello-e4'

echo "# system_server starts in the log: $(echo "$log" | grep -c 'Entered the Android system server')"
check "system_server started once" '[ "$(echo "$log" | grep -c "Entered the Android system server")" = 1 ]'
check "no native crash in the log" '[ "$(echo "$log" | grep -c "Fatal signal")" = 0 ]'
check "no Java crash in the log" '[ "$(echo "$log" | grep -c "FATAL EXCEPTION")" = 0 ]'

check "USB debugging is off" '[ "$(settings get global adb_enabled)" != 1 ]'

echo "1..$n"
[ $fails -eq 0 ]
