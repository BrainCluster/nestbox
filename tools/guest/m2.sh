# M2 exit checks: binder and ashmem. Runs inside a booted guest
# (python tools/nb.py guest test m2 --boot). Output is TAP.

n=0
fails=0
ok() { n=$((n + 1)); echo "ok $n - $1"; }
no() { n=$((n + 1)); fails=$((fails + 1)); echo "not ok $n - $1"; }
check() { if eval "$2" >/dev/null 2>&1; then ok "$1"; else no "$1"; fi; }

list=$(service list 2>&1)
echo "$list" | sed 's/^/# /'

# The context manager answers, and so does every service it names.
check "service list completes" 'echo "$list" | grep -q "^Found [0-9][0-9]* services"'
check "a service answers a call (keystore)" \
    'echo "$list" | grep -q "android.security.keystore: \[android.security.IKeystoreService\]"'
check "a second service answers (media.codec)" \
    'echo "$list" | grep -q "media.codec: \[android.media.IMediaCodecService\]"'
# healthd has no thread waiting in binder: it polls its descriptor.
check "a service that polls its binder descriptor answers (healthd)" \
    'echo "$list" | grep -q "batteryproperties: \[android.os.IBatteryPropertiesRegistrar\]"'

check "lookup of a registered service" 'service check media.codec | grep -q ": found"'
check "lookup of an unknown service" 'service check no.such.service | grep -q "not found"'

# dumpsys hands the service a pipe: a descriptor inside a transaction.
dump=$(dumpsys batteryproperties 2>&1)
check "a descriptor passed through binder is usable by the receiver" \
    'echo "$dump" | grep -q "^ac: [01] usb: [01]"'

# Twenty calls in a row from one process.
i=0
bad=0
while [ $i -lt 20 ]; do
    service check android.security.keystore | grep -q ": found" || bad=$((bad + 1))
    i=$((i + 1))
done
check "repeated calls all succeed" '[ $bad -eq 0 ]'

# Death: the service manager asked to be told when a service dies.
name=android.service.gatekeeper.IGateKeeperService
pid=$(pidof gatekeeperd)
check "gatekeeperd is running" '[ -n "$pid" ]'
logcat -c
kill -9 $pid
sleep 1
check "the service manager is told about the death" \
    'logcat -d -s ServiceManager | grep -q "service .$name. died"'
sleep 6
check "the restarted service registers again" 'service check $name | grep -q ": found"'

# Ashmem: audioserver creates regions at start and logs this when it cannot.
check "no ashmem failures in the log" \
    '[ "$(logcat -d | grep -c "error creating ashmem region")" = 0 ]'
check "/dev/ashmem and /dev/binder look like devices" '[ -c /dev/ashmem ] && [ -c /dev/binder ]'

echo "1..$n"
[ $fails -eq 0 ]
