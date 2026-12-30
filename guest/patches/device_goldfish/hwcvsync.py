#!/usr/bin/env python3
"""The emulator composer's vsync from the phone's display (Android 9).

The ticks of device/generic/goldfish/hwcomposer come from a thread that
sleeps for 1/60 s after each one, so they are slower than 60 Hz and drift
against the phone's display. With this they fall on the phone's frame times,
which the app writes to /dev/nbvsync (frameworks_native/vsync.py), or, without
them, on a 60 Hz clock that does not lose the time a tick took.

The device sets TARGET_RUNNING_WITHOUT_SYNC_FRAMEWORK, so that SurfaceFlinger
keeps listening to the ticks: this composer gives it no present fences to
notice a drift with.

Usage: hwcvsync.py <device/generic/goldfish>
"""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "frameworks_native"))
from vsync import HELPER  # noqa: E402

THREAD = "static void* hwc_vsync_thread(void* data) {\n"
OLD_WAIT = """    struct timespec wait_time;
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
"""
NEW_WAIT = """    int64_t tick = int64_t(rt.tv_sec) * 1000000000LL + rt.tv_nsec;

    while (true) {
        clock_gettime(CLOCK_MONOTONIC, &rt);
        const int64_t now = int64_t(rt.tv_sec) * 1000000000LL + rt.tv_nsec;
        nsecs_t host_time, host_period;
        if (nbVsync(now, &host_time, &host_period)) {
            // The first tick of the phone's that is still to come, and not
            // the one that was just reported.
            int64_t earliest = tick + host_period / 2;
            if (earliest < now) earliest = now;
            int64_t late = (earliest - host_time) % host_period;
            if (late < 0) late += host_period;
            tick = late == 0 ? earliest : earliest + (host_period - late);
        } else {
            tick += pdev->vsync_period_ns;
            if (tick <= now) {
                tick += ((now - tick) / pdev->vsync_period_ns + 1) * pdev->vsync_period_ns;
            }
        }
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
"""
OLD_TIME = "        int64_t timestamp = int64_t(rt.tv_sec) * 1e9 + rt.tv_nsec;\n"
NEW_TIME = "        int64_t timestamp = tick;\n"
INCLUDE = "#include <errno.h>\n"


def main():
    path = Path(sys.argv[1]) / "hwcomposer/hwcomposer.cpp"
    s = path.read_bytes().decode("utf-8")
    if any(s.count(x) != 1 for x in (THREAD, OLD_WAIT, OLD_TIME, INCLUDE)):
        sys.exit(f"hwcvsync.py: {path} is not as expected")
    s = s.replace(INCLUDE, INCLUDE + "#include <fcntl.h>\n#include <sys/mman.h>\n#include <sys/stat.h>\n#include <time.h>\n#include <utils/Timers.h>\n")
    s = s.replace(THREAD, HELPER.lstrip("\n") + THREAD)
    s = s.replace(OLD_WAIT, NEW_WAIT).replace(OLD_TIME, NEW_TIME)
    path.write_bytes(s.encode("utf-8"))
    print("hwcvsync.py: patched", path)


if __name__ == "__main__":
    main()
