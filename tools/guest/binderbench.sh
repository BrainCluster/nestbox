# Binder throughput in the guest (card R5's benchmark): AOSP's
# binderThroughputTest for arm64 and arm, copied to the container's /data/nb
# (docs/specs/rom-build.md section 6.1). Run with `nb.py guest script`.
for r in 1 2 3; do
  echo "== btt64 -w 2"; /data/nb/btt64 -w 2 -i 20000 2>&1 | grep -E "iterations per sec|50%"
  echo "== btt64 -w 4"; /data/nb/btt64 -w 4 -i 10000 2>&1 | grep -E "iterations per sec|50%"
  echo "== btt32 -w 2"; /data/nb/btt32 -w 2 -i 20000 2>&1 | grep -E "iterations per sec|50%"
done
