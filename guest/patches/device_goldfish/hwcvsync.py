#!/usr/bin/env python3
"""The emulator composers' vsync from the phone's display (Android 9 to 14).

From Android 9 the ticks SurfaceFlinger follows come from a thread of the
emulator's hardware composer: at 1/60 s after the last one (Android 9: after
it woke up, so slower than 60 Hz), which drifts against the phone's display.
With this they fall on the phone's frame times, which the app writes to
/dev/nbvsync (frameworks_native/vsync.py), or, without them, on an exact
60 Hz clock.

SurfaceFlinger must also listen to the ticks for as long as frames are
shown: TARGET_RUNNING_WITHOUT_SYNC_FRAMEWORK of the device in Android 9,
frameworks_native/keeplistening.py from Android 11.

Usage: hwcvsync.py <hwcomposer.cpp | EmuHWC2.cpp | Display.cpp | VsyncThread.cpp>
"""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "frameworks_native"))
from vsync import HELPER  # noqa: E402

INCLUDES = """#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include <utils/Timers.h>
"""
TICK = HELPER.lstrip("\n") + """// The next tick after `now`; `last` is the one before.
static int64_t nbNextTick(int64_t now, int64_t last, int64_t period) {
    nsecs_t hostTime, hostPeriod;
    if (nbVsync(now, &hostTime, &hostPeriod)) {
        // The first tick of the phone's that is still to come, and not the
        // one that was just reported.
        int64_t earliest = last + hostPeriod / 2;
        if (earliest < now) earliest = now;
        int64_t late = (earliest - hostTime) % hostPeriod;
        if (late < 0) late += hostPeriod;
        return late == 0 ? earliest : earliest + (hostPeriod - late);
    }
    int64_t tick = last + period;
    if (tick <= now) tick += ((now - tick) / period + 1) * period;
    return tick;
}

"""

# Android 11 (EmuHWC2.cpp) and 12 (Display.cpp): the same thread, laid out
# differently.
PHASED = [("""        if (lastTimeNs < 0) {
            phasedWaitNs = currentNs + kOneRefreshNs;
        } else {
            phasedWaitNs = kOneRefreshNs *
                (( currentNs - lastTimeNs) / kOneRefreshNs + 1) +
                lastTimeNs;
        }
""", """    if (lastTimeNs < 0) {
      phasedWaitNs = currentNs + kOneRefreshNs;
    } else {
      phasedWaitNs =
          kOneRefreshNs * ((currentNs - lastTimeNs) / kOneRefreshNs + 1) +
          lastTimeNs;
    }
"""), "        phasedWaitNs = nbNextTick(currentNs, lastTimeNs < 0 ? currentNs : lastTimeNs, kOneRefreshNs);\n"]

# File name: where the helper goes (before this line, or the one of these the
# file has), and the replacements, each (the texts it may be, the new one).
FILES = {
    # Android 9
    "hwcomposer.cpp": ("static void* hwc_vsync_thread(void* data) {\n", [
        (("""    struct timespec wait_time;
    wait_time.tv_sec = 0;
    wait_time.tv_nsec = pdev->vsync_period_ns;

    while (true) {
        int err = nanosleep(&wait_time, NULL);
        if (err == -1) {
            if (errno == EINTR) {
                break;
            }
            ALOGE("error in vsync thread: %s", strerror(errno));
        }
""",), """    int64_t tick = int64_t(rt.tv_sec) * 1000000000LL + rt.tv_nsec;

    while (true) {
        clock_gettime(CLOCK_MONOTONIC, &rt);
        tick = nbNextTick(int64_t(rt.tv_sec) * 1000000000LL + rt.tv_nsec, tick, pdev->vsync_period_ns);
        struct timespec until;
        until.tv_sec = tick / 1000000000LL;
        until.tv_nsec = tick % 1000000000LL;
        int err = clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &until, NULL);
        if (err != 0) {
            if (err == EINTR) {
                break;
            }
            ALOGE("error in vsync thread: %s", strerror(err));
        }
"""),
        (("        int64_t timestamp = int64_t(rt.tv_sec) * 1e9 + rt.tv_nsec;\n",),
         "        int64_t timestamp = tick;\n"),
    ]),
    "EmuHWC2.cpp": ("using namespace HWC2;\n", [PHASED]),
    "Display.cpp": ("namespace android {\n", [PHASED]),
    # Android 13, and 14 (in composer3's own namespace)
    "VsyncThread.cpp": (("namespace android {\n",
                         "namespace aidl::android::hardware::graphics::composer3::impl {\n"), [
        (("    auto nextVsync = GetNextVsyncInPhase(vsyncPeriod, mPreviousVsync, now);\n",
          "    TimePoint nextVsync = GetNextVsyncInPhase(vsyncPeriod, mPreviousVsync, now);\n"),
         "    const auto nbNanos = [](auto t) {\n"
         "        return std::chrono::duration_cast<std::chrono::nanoseconds>(t.time_since_epoch()).count();\n"
         "    };\n"
         "    auto nextVsync = asTimePoint(\n"
         "        nbNextTick(nbNanos(now), nbNanos(mPreviousVsync), vsyncPeriod.count()));\n"),
    ]),
}


def main():
    path = Path(sys.argv[1])
    before, changes = FILES[path.name]
    s = path.read_bytes().decode("utf-8")
    if not isinstance(before, str):
        before = next((b for b in before if b in s), before[0])
    ok = s.count(before) == 1 and s.count("\n#include ") > 0
    for olds, new in changes:
        found = [old for old in olds if old in s]
        ok = ok and len(found) == 1 and s.count(found[0]) == 1
        if ok:
            s = s.replace(found[0], new)
    if not ok:
        sys.exit(f"hwcvsync.py: {path} is not as expected")
    # The includes go after the file's own last one, the helper before the thread.
    at = s.index("\n", s.rindex("\n#include ") + 1) + 1
    if at > s.index(before):
        sys.exit(f"hwcvsync.py: {path} is not as expected")
    s = s[:at] + INCLUDES + s[at:]
    s = s.replace(before, TICK + before)
    path.write_bytes(s.encode("utf-8"))
    print("hwcvsync.py: patched", path)


if __name__ == "__main__":
    main()
