# Card C9: the guest's debuggerd accepts a crash request and writes a
# tombstone. Needs a booted guest. TAP.
logcat -c -b crash 2>/dev/null
touch /data/local/tmp/c9.mark
sleep 1
sh -c 'kill -SEGV $$'
i=0
while [ $i -lt 20 ] && ! logcat -d -b crash 2>/dev/null | grep -q "Build fingerprint"; do sleep 0.5; i=$((i + 1)); done
logcat -d -b crash 2>/dev/null | grep -E "Cmdline|pid: |signal " | head -4 | sed 's/^/# /'
if logcat -d -b crash 2>/dev/null | grep -q "Build fingerprint"; then echo "ok 1 - debuggerd reports the crash"; else echo "not ok 1 - debuggerd reports the crash"; logcat -d | grep -iE "debuggerd|tombstone|crash_dump" | tail -5 | sed 's/^/# /'; fi
sleep 1
new=$(find /data/tombstones -type f -newer /data/local/tmp/c9.mark 2>/dev/null | head -1)
echo "# new tombstone: ${new:-none}"
if [ -n "$new" ]; then echo "ok 2 - a tombstone is written"; else echo "not ok 2 - a tombstone is written"; fi
rm -f /data/local/tmp/c9.mark
echo "1..2"
