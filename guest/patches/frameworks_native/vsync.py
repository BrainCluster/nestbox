#!/usr/bin/env python3
"""SurfaceFlinger's vsync from the phone's display (Android 4.4, 5.1, 7.1).

Without a hardware composer SurfaceFlinger makes its own 60 Hz ticks
(VSyncThread), which drift against the phone's display: frames beat against
each other. The app can now write the phone's frame times to /dev/nbvsync:

    u32 magic "NBVS", u32 sequence (odd while it writes),
    s64 time of one tick (CLOCK_MONOTONIC, ns), s64 period (ns)

The ticks then fall on time + n * period. Without the file, or when it was
last written more than 5 s ago, SurfaceFlinger ticks by itself as before.

The device sets TARGET_RUNNING_WITHOUT_SYNC_FRAMEWORK, so that DispSync keeps
listening to the ticks while frames are shown: it has no fences to notice a
drift with.

Usage: vsync.py <frameworks/native>
"""
import sys
from pathlib import Path

HELPER = """
// Nestbox: the phone's frame times, written by the app.
struct NbVsync {
    uint32_t magic;
    uint32_t seq;
    int64_t time;
    int64_t period;
};

static bool nbVsync(nsecs_t now, nsecs_t* outTime, nsecs_t* outPeriod) {
    // Only the VSyncThread comes here.
    static volatile NbVsync* shared = NULL;
    static nsecs_t nextTry = 0;
    if (shared == NULL) {
        if (now < nextTry) return false;
        nextTry = now + 1000000000LL;
        int fd = open("/dev/nbvsync", O_RDONLY | O_CLOEXEC);
        if (fd < 0) return false;
        struct stat st;
        if (fstat(fd, &st) == 0 && st.st_size >= (off_t) sizeof(NbVsync)) {
            void* p = mmap(NULL, sizeof(NbVsync), PROT_READ, MAP_SHARED, fd, 0);
            if (p != MAP_FAILED) shared = (volatile NbVsync*) p;
        }
        close(fd);
        if (shared == NULL) return false;
    }
    for (int i = 0; i < 4; i++) {
        uint32_t seq = shared->seq;
        __sync_synchronize();
        nsecs_t time = shared->time;
        nsecs_t period = shared->period;
        __sync_synchronize();
        if ((seq & 1) != 0 || seq != shared->seq) continue;
        if (shared->magic != 0x5356424e) return false;  // "NBVS"
        if (period < 8000000LL || period > 34000000LL) return false;
        if (time > now + 1000000000LL || time < now - 5000000000LL) return false;
        *outTime = time;
        *outPeriod = period;
        return true;
    }
    return false;
}

"""
LOOP = "bool HWComposer::VSyncThread::threadLoop() {\n"
OLD = """    mNextFakeVSync = next_vsync + period;
"""
NEW = """    static nsecs_t lastVsync = 0;
    nsecs_t hostTime, hostPeriod;
    if (nbVsync(now, &hostTime, &hostPeriod)) {
        // The first tick of the phone's that is still to come, and not
        // the one that was just reported.
        nsecs_t earliest = lastVsync + hostPeriod / 2;
        if (earliest < now) earliest = now;
        nsecs_t late = (earliest - hostTime) % hostPeriod;
        if (late < 0) late += hostPeriod;
        next_vsync = late == 0 ? earliest : earliest + (hostPeriod - late);
        mNextFakeVSync = next_vsync + hostPeriod;
    } else {
        mNextFakeVSync = next_vsync + period;
    }
    lastVsync = next_vsync;
"""
INCLUDE = "#include <utils/Errors.h>\n"


def main():
    base = Path(sys.argv[1]) / "services/surfaceflinger/DisplayHardware"
    path = base / "HWComposer_hwc1.cpp"
    if not path.exists():
        path = base / "HWComposer.cpp"
    s = path.read_bytes().decode("utf-8")
    if s.count(LOOP) != 1 or s.count(OLD) != 1 or s.count(INCLUDE) != 1 or "namespace android {\n" not in s:
        sys.exit(f"vsync.py: {path} is not as expected")
    s = s.replace(INCLUDE, "#include <fcntl.h>\n#include <sys/mman.h>\n#include <sys/stat.h>\n#include <unistd.h>\n" + INCLUDE)
    s = s.replace(LOOP, HELPER.lstrip("\n") + LOOP).replace(OLD, NEW)
    path.write_bytes(s.encode("utf-8"))
    print("vsync.py: patched", path)


if __name__ == "__main__":
    main()
