# Card Y6: run in a container with 32-bit translation on (the 4.4 ROM's
# sh is 32-bit, so it runs under nb-a32 itself). Starts 32-bit and 64-bit
# programs and shows what the guest sees of itself. Copied to
# /data/local/tmp with bench32 and bench64 by `nb.py` (see the card).
echo "sh: started"
cd /data/local/tmp
echo "cwd: $(pwd)"
/system/bin/toolbox ls /system/bin/toolbox /data/local/tmp/a32.sh
echo "--- 32-bit static program (exec through the shim, under nb-a32)"
./bench32 0 | /system/bin/toolbox grep total
echo "exit $?"
echo "--- 64-bit static program (native loader)"
./bench64 0 | /system/bin/toolbox grep total
echo "--- pipes and subshells"
echo abc | (read x; echo "read: $x")
echo "--- the guest's own view"
/system/bin/toolbox cat /proc/self/cmdline | /system/bin/toolbox od -c | /system/bin/toolbox grep -c ''
/system/bin/toolbox readlink /proc/self/exe
/system/bin/toolbox grep -c '' /proc/self/maps
echo "sh: done"
