# Writes the guest's log buffers to /data/logdump.txt (diagnostics):
# python tools/nb.py guest script tools/guest/logdump.sh
/system/bin/logcat -d -b main,system,crash -v brief > /data/logdump.txt 2>&1
echo "lines: $(wc -l < /data/logdump.txt)"
