#!/bin/sh
# Development helper: rebuild the app, restart the guest through the app's
# own service (GPU rendering), wait, and print the renderer's log.
#   sh tools/gpu_cycle.sh [seconds to wait, default 30] [open]
# With "open" the display activity is brought up as well.
set -e
cd "$(dirname "$0")/.."
# adb from the SDK named in local.properties, unless $ADB is set.
ADB="${ADB:-$(python -c 'import sys; sys.path.insert(0, "tools"); import nb; print(nb.adb_path())')}"
./gradlew.bat -q ${NB_GRADLE_ARGS:-} :app:assembleDebug 2>&1 | grep -E "^e:|error:|FAILED" | head -10 || true
python tools/nb.py root "am start-foreground-service -n org.nestbox.app/.VmService -a org.nestbox.app.STOP >/dev/null; sleep 3; am force-stop org.nestbox.app" >/dev/null
"$ADB" install -r app/build/outputs/apk/debug/app-debug.apk | tail -1
"$ADB" logcat -c
python tools/nb.py root "am start-foreground-service -n org.nestbox.app/.VmService -a org.nestbox.app.START" >/dev/null
"$ADB" shell sleep "${1:-30}"
if [ "$2" = open ]; then
    python tools/nb.py root "am start -n org.nestbox.app/.DisplayActivity" >/dev/null
    "$ADB" shell sleep 4
fi
"$ADB" logcat -d | grep -E "NestboxGL|Nestbox :|Fatal signal" \
    | grep -v "GL connection\|attempting\|successful\|eglInit\|egl: \|sufficient\|enough" \
    | cut -c32-260 | tail -30
