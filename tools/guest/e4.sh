# Card E4 checks that run inside an Android 4.4 guest (Google's emulator
# image): python tools/nb.py guest test e4 --boot 2
# (guest setup --rootfs 19 first). Output is TAP.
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

# One CPU (the uniprocessor profile): this shell and system_server.
check "this shell runs on one CPU" \
    '! grep Cpus_allowed_list /proc/self/status | grep -qE "[-,]"'

# Screen and touch.
inp=$(dumpsys input)
check "the touch screen is found" 'echo "$inp" | grep -q "nestbox-input"'

# The /dev/log logger (Nestbox emulates it): logcat reads what the
# framework wrote, with the writer's pid on each entry.
log=$(logcat -d -v process)
check "logcat reads the boot's log" 'echo "$log" | grep -q "Entered the Android system server"'
sspid=$(ps | grep -E " system_server\$" | while read u p rest; do echo $p; done)
echo "# system_server pid $sspid"
check "system_server's entries carry its pid" 'echo "$log" | grep "ActivityManager" | grep -q "($sspid)"'
log -t nb-e4 hello-e4
check "a new entry can be written and read back" 'logcat -d -s nb-e4 | grep -q hello-e4'

echo "# system_server starts in the log: $(echo "$log" | grep -c 'Entered the Android system server')"
check "system_server started once" '[ "$(echo "$log" | grep -c "Entered the Android system server")" = 1 ]'
check "no native crash in the log" '[ "$(echo "$log" | grep -c "Fatal signal")" = 0 ]'
check "no Java crash in the log" '[ "$(echo "$log" | grep -c "FATAL EXCEPTION")" = 0 ]'

echo "1..$n"
[ $fails -eq 0 ]
