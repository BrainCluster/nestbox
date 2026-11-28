# Diagnostics: stacks of the guest's netd.
p=$(pidof netd)
echo "netd pid $p"
/system/bin/debuggerd -b $p 2>&1 | head -60
