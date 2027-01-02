#!/usr/bin/env python3
"""SurfaceFlinger keeps following the composer's vsync (Android 11 to 15).

It listens to the composer's ticks until it has six of them, works out the
rate, and stops; only present fences would tell it later that it drifts, and
the emulator's composer has none that say when a picture was shown. The
phone's display clock, which the ticks follow (device_goldfish/hwcvsync.py),
is never quite the rate of those six. Android's own setting for this,
ro.surface_flinger.running_without_sync_framework, does not help from
Android 11 on: each time SurfaceFlinger listens again it first forgets the
rate, several times a second.

With this it does not stop while apps ask for frames (each request sets
mLastResyncTime), and stops 750 ms after the last one; that is also when the
next request makes it listen again.

In Android 14 what listens is a class of its own, one for each display
(VsyncSchedule); the scheduler, which knows the last request, tells it.
Android 15's differs in how the calls are written.

Usage: keeplistening.py <frameworks/native>
"""
import sys
from pathlib import Path

START = "void Scheduler::addResyncSample("
OLD = """        }
    }

    if (needsHwVsync) {
"""
NEW = """            // Nestbox: keep listening while apps ask for frames.
            if (systemTime() - mLastResyncTime.load() < ms2ns(750)) needsHwVsync = true;
        }
    }

    if (needsHwVsync) {
"""

# Android 14: file, and its replacements.
NEW14 = {
    "VsyncSchedule.h": [(
        """    bool addResyncSample(ISchedulerCallback&, TimePoint timestamp,
                         ftl::Optional<Period> hwcVsyncPeriod);
""", """    // Nestbox: with `keep` they stay enabled.
    bool addResyncSample(ISchedulerCallback&, TimePoint timestamp,
                         ftl::Optional<Period> hwcVsyncPeriod, bool keep = false);
""")],
    "VsyncSchedule.cpp": [(
        """                                    ftl::Optional<Period> hwcVsyncPeriod) {
    bool needsHwVsync = false;
""", """                                    ftl::Optional<Period> hwcVsyncPeriod, bool keep) {
    bool needsHwVsync = false;
"""), (
        """                                                            &periodFlushed);
        }
    }
    if (needsHwVsync) {
""", """                                                            &periodFlushed);
            needsHwVsync |= keep;
        }
    }
    if (needsHwVsync) {
""")],
    "Scheduler.cpp": [(
        """    return schedule->addResyncSample(mSchedulerCallback, TimePoint::fromNs(timestamp),
                                     hwcVsyncPeriod);
""", """    // Nestbox: keep listening while apps ask for frames.
    const bool keep = systemTime() - mLastResyncTime.load() < ms2ns(750);
    return schedule->addResyncSample(mSchedulerCallback, TimePoint::fromNs(timestamp),
                                     hwcVsyncPeriod, keep);
""")],
}

# Android 15.
NEW15 = {
    "VsyncSchedule.h": [(
        """    bool addResyncSample(TimePoint timestamp, ftl::Optional<Period> hwcVsyncPeriod);
""", """    // Nestbox: with `keep` they stay enabled.
    bool addResyncSample(TimePoint timestamp, ftl::Optional<Period> hwcVsyncPeriod,
                         bool keep = false);
""")],
    "VsyncSchedule.cpp": [(
        """addResyncSample(TimePoint timestamp, ftl::Optional<Period> hwcVsyncPeriod) {
""", """addResyncSample(TimePoint timestamp, ftl::Optional<Period> hwcVsyncPeriod,
                                    bool keep) {
"""), NEW14["VsyncSchedule.cpp"][1]],
    "Scheduler.cpp": [(
        """    return schedule->addResyncSample(TimePoint::fromNs(timestamp), hwcVsyncPeriod);
""", """    // Nestbox: keep listening while apps ask for frames.
    const bool keep = systemTime() - mLastResyncTime.load() < ms2ns(750);
    return schedule->addResyncSample(TimePoint::fromNs(timestamp), hwcVsyncPeriod, keep);
""")],
}


def android14(folder, edits):
    done = {}
    for name, changes in edits.items():
        s = (folder / name).read_bytes().decode("utf-8")
        for old, new in changes:
            if s.count(old) != 1:
                sys.exit(f"keeplistening.py: {folder / name} is not as expected")
            s = s.replace(old, new)
        done[name] = s
    for name, s in done.items():
        (folder / name).write_bytes(s.encode("utf-8"))
        print("keeplistening.py: patched", folder / name)


def main():
    path = Path(sys.argv[1]) / "services/surfaceflinger/Scheduler/Scheduler.cpp"
    s = path.read_bytes().decode("utf-8")
    if "schedule->addResyncSample(" in s:
        new = "addResyncSample(TimePoint::fromNs(timestamp), hwcVsyncPeriod)" in s
        android14(path.parent, NEW15 if new else NEW14)
        return
    at = s.find(START)
    end = s.find("\n}\n", at)
    body = s[at:end]
    if s.count(START) != 1 or body.count(OLD) != 1 or "if (mPrimaryHWVsyncEnabled) {" not in body \
            or "mLastResyncTime.exchange(now)" not in s:
        sys.exit(f"keeplistening.py: {path} is not as expected")
    path.write_bytes((s[:at] + body.replace(OLD, NEW) + s[end:]).encode("utf-8"))
    print("keeplistening.py: patched", path)


if __name__ == "__main__":
    main()
