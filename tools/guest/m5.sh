# M5 network checks (python tools/nb.py guest test m5 --boot 2). Output is
# TAP. Needs internet on the phone, and the app's network access switched on.

n=0
fails=0
ok() { n=$((n + 1)); echo "ok $n - $1"; }
no() { n=$((n + 1)); fails=$((fails + 1)); echo "not ok $n - $1"; }
check() { if eval "$2" >/dev/null 2>&1; then ok "$1"; else no "$1"; fi; }

t0=$(date +%s)
while [ "$(getprop sys.boot_completed)" != 1 ] && [ $(($(date +%s) - t0)) -lt 120 ]; do
    sleep 1
done
check "sys.boot_completed is 1" '[ "$(getprop sys.boot_completed)" = 1 ]'

# Native: libc's resolver asks dnsproxyd, which the supervisor answers.
out=$(ping -c 1 -W 3 example.org 2>&1)
echo "$out" | head -1 | sed 's/^/# /'
check "a name resolves (ping example.org)" 'echo "$out" | grep -q "^PING example.org ([0-9.]*)"'
check "an unknown name fails cleanly" '! ping -c 1 -W 1 no-such-host.invalid'

# Native TCP, by address and by name. Every connect also goes through
# fwmarkd, which the supervisor answers.
check "TCP connect by address" 'toybox nc -w 5 1.1.1.1 80 </dev/null'
# toybox nc stops reading when its input ends, so the input stays open
# for the reply.
reply=$( (printf 'HEAD / HTTP/1.0\r\nHost: example.org\r\n\r\n'; sleep 3) | toybox nc -w 5 example.org 80 2>&1)
echo "$reply" | head -1 | sed 's/^/# /'
check "HTTP over TCP by name" 'echo "$reply" | grep -q "^HTTP/1\.[01] [23]"'

# Framework: NestboxNet's network is the default, and the framework's own
# connectivity check (Java DNS and HTTP, in system_server) passes.
waited=0
while ! dumpsys connectivity | grep -q "everValidated{true}" && [ $waited -lt 40 ]; do
    sleep 1
    waited=$((waited + 1))
done
conn=$(dumpsys connectivity)
echo "# validated after about $waited s"
check "NestboxNet is running" '[ -n "$(pidof org.nestbox.guest.net)" ]'
check "there is a default network" 'echo "$conn" | grep -q "^Active default network: [0-9]"'
# Wi-Fi to apps (network.md section 6).
# Android 12 and later print the agent as "ni{WIFI CONNECTED ...".
check "it is Wi-Fi and connected" 'echo "$conn" | grep -qE "type: WIFI\[\], state: CONNECTED/CONNECTED|ni\{WIFI CONNECTED"'
check "the framework validated it (internet works from Java)" 'echo "$conn" | grep -qE "everValidated\{true\}| everValidated "'

# The netd stub served system_server's commands.
check "netd commands succeed (no NativeDaemonConnector errors)" \
    '[ "$(logcat -d | grep -c "NativeDaemonConnector.*Error\|NetdConnector.*Communications error")" -le 1 ]'

echo "1..$n"
[ $fails -eq 0 ]
