#!/usr/bin/env python3
"""OpenSL ES: the "end of the sound" callback without the player's lock (all versions).

When a player's buffer queue runs empty, AudioTrack's thread calls the app's
play callback (SL_PLAYEVENT_HEADATEND) while it holds the player's lock. An
app that stops or pauses the player there, or asks for its state, waits for
that lock for ever, and with it the app's own thread at its next call: the
app hangs. The callback now comes after the lock is released, where the
queue's and the prefetch callbacks already are. AOSP has this from 4.1 to 13.

Usage: headatend.py <frameworks/wilhelm>
"""
import sys
from pathlib import Path

HELD = "            audioPlayer_dispatch_headAtEnd_lockPlay(ap, false /*set state to paused?*/, false);\n"
LOCK = """        // retrieve data from the buffer queue
        interface_lock_exclusive(&ap->mBufferQueue);
"""
CLIENT = """        interface_unlock_exclusive(&ap->mBufferQueue);

        // notify client
"""

path = Path(sys.argv[1]) / "src/android/AudioPlayer_to_android.cpp"
s = path.read_bytes().decode("utf-8")
at = max(s.find("audioTrack_callBack_pullFromBuffQueue("),
         s.find("size_t audioTrack_handleMoreData_lockPlay("))  # Android 13
if at < 0 or any(s.count(t) != 1 for t in (HELD, LOCK, CLIENT)) \
        or not at < s.index(LOCK) < s.index(HELD) < s.index(CLIENT):
    sys.exit(f"headatend.py: {path} is not as expected")
s = s.replace(LOCK, "        bool nestboxHeadAtEnd = false;\n" + LOCK)
s = s.replace(HELD, "            nestboxHeadAtEnd = true;  // Nestbox: told below, without the lock\n")
s = s.replace(CLIENT, CLIENT + """        if (nestboxHeadAtEnd) {
            audioPlayer_dispatch_headAtEnd_lockPlay(ap, false /*set state to paused?*/, true);
        }
""")
path.write_bytes(s.encode("utf-8"))
print("headatend.py: patched", path)
