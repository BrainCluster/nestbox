#!/usr/bin/env python3
"""Android 4.4's GL thread state is forgotten when it is freed (card E4).

4.4's goldfish GL libraries keep a thread's EGL state (EGLThreadInfo, with
its renderer connection) in a pthread key and cache the pointer in bionic's
TLS_SLOT_OPENGL. When the thread exits, the key's destructor frees both but
leaves the slot pointing at them. libEGL's own key destructor runs after it
and releases a context that is still current (eglReleaseThread, then the
driver's eglMakeCurrent), which reads the slot and calls through the freed
connection: apps whose GL thread ends with a context bound crash on exit
(Gallery: SIGSEGV in eglMakeCurrent, "Unfortunately, Gallery has
stopped"). Later versions clear the slot in the destructor; so does this.
The release then finds no state, so nothing is current and it does nothing.

Usage: threadinfo44.py <device/generic/goldfish>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1]) / "opengl/system/OpenglSystemCommon/ThreadInfo.cpp"
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()

old = "        delete ti->hostConn;\n        delete ti;\n"
new = (old
       + "#ifdef HAVE_ANDROID_OS\n"
       + "        // Nestbox (card E4): the slot still pointed at the freed state.\n"
       + "        ((uint32_t *)__get_tls())[TLS_SLOT_OPENGL] = 0;\n"
       + "#endif\n")
if s.count(old) != 1:
    sys.exit(f"threadinfo44.py: expected one match in {path}:\n{old}")
s = s.replace(old, new)

with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s)
