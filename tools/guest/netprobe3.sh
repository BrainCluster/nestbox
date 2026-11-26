# Is NestboxNet installed and has the framework got a network?
pm list packages -f | grep -i nestbox
pm dump org.nestbox.guest.net | grep -E "CONNECTIVITY_INTERNAL|flags=|privateFlags" | head -4
echo "pid: $(pidof org.nestbox.guest.net)"
logcat -d | grep -E "NestboxNet|ConnectivityService.*(NetworkAgent|registerNetworkAgent|eth0|validat)" | tail -10 | cut -c1-200
dumpsys connectivity | grep -E "Active default network|NetworkAgentInfo" | head -4 | cut -c1-240
