#!/usr/bin/env python3
"""AudioTrack: two threads may wait for room in one sound buffer (all versions).

The sound server wakes one waiting thread, and only if its wake flag was
clear; the thread clears the flag before it waits again. When two of an app's
threads write to the same AudioTrack, the woken one may finish its write
without waiting again: the flag stays set, no more wake-ups come and the other
thread waits for ever, even with an empty buffer. If that is the app's main
thread, the app hangs (seen when a game resumes its sound). A wait without a
time limit now looks at the buffer again twice a second.

Usage: writers.py <frameworks/av>
"""
import sys
from pathlib import Path

av = Path(sys.argv[1])
path = next((p for p in (av / "media/libaudioclient/AudioTrackShared.cpp",
                         av / "media/libmedia/AudioTrackShared.cpp") if p.exists()), None)
if path is None:
    sys.exit("writers.py: no AudioTrackShared.cpp")
s = path.read_bytes().decode("utf-8")
OLD = """        case TIMEOUT_INFINITE:
            ts = NULL;
"""
start = s.find("ClientProxy::obtainBuffer(")
end = s.find("ClientProxy::releaseBuffer(")
at = s.find(OLD, start, end)
if not 0 <= start < at < end or "ETIMEDOUT:" not in s[at:end]:
    sys.exit(f"writers.py: {path} is not as expected")
s = s[:at] + """        case TIMEOUT_INFINITE:
            // Nestbox: another thread may have taken the only wake-up; look again
            remaining.tv_sec = 0;
            remaining.tv_nsec = 500000000;
            ts = &remaining;
""" + s[at + len(OLD):]
path.write_bytes(s.encode("utf-8"))
print("writers.py: patched", path)
