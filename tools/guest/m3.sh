# M3 exit checks: headless boot. Runs inside a guest that was just started
# (python tools/nb.py guest test m3 --boot 2). Output is TAP.

n=0
fails=0
ok() { n=$((n + 1)); echo "ok $n - $1"; }
no() { n=$((n + 1)); fails=$((fails + 1)); echo "not ok $n - $1"; }
check() { if eval "$2" >/dev/null 2>&1; then ok "$1"; else no "$1"; fi; }

# Wait for the framework to finish booting.
t0=$(date +%s)
waited=0
while [ "$(getprop sys.boot_completed)" != 1 ] && [ $waited -lt 120 ]; do
    sleep 1
    waited=$(($(date +%s) - t0))
done
echo "# sys.boot_completed after about $waited s of waiting in this script"
check "sys.boot_completed is 1" '[ "$(getprop sys.boot_completed)" = 1 ]'

# Let the first activities settle before talking to the activity manager.
sleep 5
ss=$(pidof system_server)
check "system_server is running" '[ -n "$ss" ]'
check "surfaceflinger is running" '[ -n "$(pidof surfaceflinger)" ]'
check "netd is running" '[ -n "$(pidof netd)" ]'
check "the boot animation has ended" '[ "$(getprop init.svc.bootanim)" = stopped ]'

list=$(service list 2>&1)
for s in activity package window input power display SurfaceFlinger network_management; do
    check "service $s is registered" 'echo "$list" | grep -q "	$s: \["'
done

pkgs=$(pm list packages 2>&1)
echo "# $(echo "$pkgs" | grep -c '^package:') packages"
check "pm list packages answers" '[ "$(echo "$pkgs" | grep -c "^package:")" -ge 30 ]'
check "pm knows the settings app" 'echo "$pkgs" | grep -q "^package:com.android.settings$"'
check "pm path resolves an apk" 'pm path com.android.settings | grep -q "^package:/system/"'

# am must do its job and then exit: its binder threads only leave the
# driver when the descriptor is closed (binder flush).
out=$(am start -W -n com.android.settings/.Settings 2>&1)
echo "$out" | sed 's/^/# /'
check "am start reports success" 'echo "$out" | grep -q "^Status: ok"'
sleep 2
check "the started activity is resumed" \
    'dumpsys activity activities | grep -q "mResumedActivity:.*com.android.settings/.Settings"'
check "its process exists" '[ -n "$(pidof com.android.settings)" ]'
check "a window of it is on screen" 'dumpsys window windows | grep -q "mCurrentFocus=.*com.android.settings"'

check "am force-stop works" 'am force-stop com.android.settings && sleep 1 && [ -z "$(pidof com.android.settings)" ]'
check "settings put and get round-trip" \
    'settings put global nb_test 42 && [ "$(settings get global nb_test)" = 42 ]'

# The emulated devices.
check "/dev/graphics/fb0 looks like a device" '[ -c /dev/graphics/fb0 ]'
check "/dev/goldfish_pipe looks like a device" '[ -c /dev/goldfish_pipe ]'

# Nothing may have fallen over while the checks ran.
check "system_server kept its pid" '[ "$(pidof system_server)" = "$ss" ]'
crashes=$(logcat -d | grep -c "Fatal signal")
echo "# native crashes in the log: $crashes"
echo "# system_server starts in the log: $(logcat -d | grep -c 'Entered the Android system server')"
check "no native crash in the log" '[ "$crashes" = 0 ]'

echo "1..$n"
[ $fails -eq 0 ]
