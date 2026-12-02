# Runs a command on the test phone with a watchdog (`nb.py test a32`): a
# runaway translated program must never exhaust the phone's memory, which
# panics its kernel ("System is deadlocked on memory", 2026-12-02).
#
#   sh a32-guard.sh SECONDS COMMAND [ARGS...]
#
# Kills the command (its whole process group) when its memory passes 1 GB,
# when the phone's available memory drops under 1.5 GB, or after SECONDS.
# Prints "a32-guard: ..." when it does; exits with the command's status.
limit=$1
shift
set -m
"$@" &
p=$!
i=0
while kill -0 $p 2>/dev/null; do
  rss=$(sed -n 's/^VmRSS: *\([0-9]*\).*/\1/p' /proc/$p/status 2>/dev/null)
  avail=$(sed -n 's/^MemAvailable: *\([0-9]*\).*/\1/p' /proc/meminfo)
  why=""
  [ "${rss:-0}" -gt 1000000 ] && why="memory ${rss} kB"
  [ "${avail:-9999999}" -lt 1500000 ] && why="phone memory low (${avail} kB available)"
  [ $i -ge $((limit * 5)) ] && why="over ${limit} s"
  if [ -n "$why" ]; then
    echo "a32-guard: killed: $why"
    kill -9 -$p 2>/dev/null || kill -9 $p
    break
  fi
  i=$((i + 1))
  sleep 0.2
done
wait $p
