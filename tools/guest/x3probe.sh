# Card X3 probe: does the guest's framework sync the clipboard with the
# host, and what keyboard maps does it have?
for f in /system/framework/services.jar /system/framework/oat/arm64/services.odex /system/framework/arm64/services.odex; do
  [ -e "$f" ] || continue
  n=$(grep -c "pipe:clipboard" "$f")
  m=$(grep -c "HostClipboardMonitor" "$f")
  echo "$f: pipe:clipboard $n, HostClipboardMonitor $m"
done
ls /system/usr/keylayout/ | head -40
grep -m1 '^type' /system/usr/keychars/Generic.kcm
grep -m1 '^type' /system/usr/keychars/Virtual.kcm
getprop ro.kernel.qemu
settings get secure show_ime_with_hard_keyboard
settings get secure default_input_method
