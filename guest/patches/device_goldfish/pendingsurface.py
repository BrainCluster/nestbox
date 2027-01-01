#!/usr/bin/env python3
"""A window surface destroyed while current goes away (Android 9).

eglDestroySurface leaves a surface that is current for the next
eglMakeCurrent to destroy. Android 9's asks whether the variable that holds
the surface is a surface, not what it holds, and forgets it. Turning the
screen off does this once: each time kept a window of the screen's size, about
11 MB of GPU memory, until the guest stopped. Android 10 asks no more.

nb-run patches the ROMs built without this at boot (PATCHES).

Usage: pendingsurface.py <egl.cpp>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1])
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()

OLD = "    if (!s_display.isSurface(surface)) {\n        *surface = NULL;\n"
NEW = "    if (!s_display.isSurface(*surface)) {  // Nestbox\n        *surface = NULL;\n"
if s.count(OLD) != 1:
    sys.exit(f"pendingsurface.py: expected one place in {path}, found {s.count(OLD)}")
with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s.replace(OLD, NEW))
print("pendingsurface.py: patched", path)
