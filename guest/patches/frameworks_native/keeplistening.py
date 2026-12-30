#!/usr/bin/env python3
"""SurfaceFlinger keeps following the composer's vsync (Android 11 to 13).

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


def main():
    path = Path(sys.argv[1]) / "services/surfaceflinger/Scheduler/Scheduler.cpp"
    s = path.read_bytes().decode("utf-8")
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
