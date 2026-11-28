# Diagnostics (card B11): the binder receive buffers a guest process maps,
# by inode, and the supervisor's copies. Run on the phone as root:
#   python tools/nb.py root "sh /data/local/tmp/nb/binder_maps.sh hwservicemanager"
name="$1"
for p in $(ls /proc | grep -E '^[0-9]+$'); do
    if tr '\0' ' ' < /proc/$p/cmdline 2>/dev/null | grep -q "libnb_loader.*/$name"; then
        echo "== $name pid $p"
        grep -E 'nb-binder' /proc/$p/maps
        for f in /proc/$p/fd/*; do
            l=$(readlink $f)
            case "$l" in *nb-binder*|socket*) echo "fd ${f##*/} -> $l inode $(stat -L -c %i $f 2>/dev/null)";; esac
        done
    fi
done
s=$(pgrep -f 'libnb_run.so run .*--boot' | head -1)
echo "== supervisor $s"
for f in /proc/$s/fd/*; do
    l=$(readlink $f)
    case "$l" in *nb-binder*) echo "fd ${f##*/} inode $(stat -L -c %i $f)";; esac
done | sort -n -k4 | head -80
