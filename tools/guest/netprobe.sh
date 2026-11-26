# Network diagnostics inside the guest (python tools/nb.py guest script ...).
echo "--- sockets"
ls -l /dev/socket/ | grep -E "netd|dnsproxyd|fwmarkd|mdns"
echo "--- netd"
pidof netd && echo "netd running" || echo "netd not running"
echo "--- dns properties"
getprop | grep -E "dns|net\.(hostname|change)"
echo "--- interfaces"
ls /sys/class/net 2>&1
ip addr 2>&1 | head -8
echo "--- tcp connect by address (1.1.1.1:80)"
toybox nc -w 3 1.1.1.1 80 </dev/null 2>&1 && echo "connect ok" || echo "connect failed"
echo "--- name lookup"
ping -c 1 -W 2 example.org 2>&1 | head -2
echo "--- framework view"
dumpsys connectivity 2>&1 | grep -E "Active default network|NetworkAgentInfo|Current Networks" | head -5
logcat -d | grep -E "NetdConnector|DnsProxy|Netd  " | grep -v iptables | tail -5
