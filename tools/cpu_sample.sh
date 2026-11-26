#!/system/bin/sh
# Runs on the phone as root: CPU use of the processes of one app uid over
# SECONDS, as percent of one core, busiest first, and their sum.
#   cpu_sample.sh <uid> <seconds>
uid=$1
secs=${2:-2}
# The second report of top covers exactly the interval between the two.
top -b -n 2 -d "$secs" -u "$uid" -o %CPU,ARGS -s 1 \
    | awk '/^%CPU/ { report++; next } report == 2 && $1 + 0 > 0' \
    | sed -E 's#/data/app/[^ ]*/lib/arm64/##; s#libnb_loader.so [0-9]+:##' \
    | cut -c1-70 > /data/local/tmp/nb/cpu.out
head -10 /data/local/tmp/nb/cpu.out
awk '{ t += $1 } END { printf "total %.0f%% of one core\n", t }' /data/local/tmp/nb/cpu.out
