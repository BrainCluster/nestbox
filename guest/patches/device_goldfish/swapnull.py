#!/usr/bin/env python3
"""eglSwapBuffers after the window is gone (Android 4.4, 5.1 and 7.1).

When an app's window goes away while its drawing thread goes on, the
goldfish eglSwapBuffers fails to get the next buffer, keeps NULL and
returns EGL_BAD_ALLOC. The next call queues that NULL and crashes the app
in libgui. A phone's driver goes on returning an error; so does the
goldfish library from Android 8, with the check added here.

Usage: swapnull.py <egl.cpp>
"""
import re
import sys
from pathlib import Path

path = Path(sys.argv[1])
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()

s, n = re.subn(
    r"(EGLBoolean egl_window_surface_t::swapBuffers\(\)\n\{\n+"
    r"    DEFINE_AND_VALIDATE_HOST_CONNECTION\(EGL_FALSE\);\n)",
    r"\1\n    // Nestbox: the last call found the window gone.\n"
    r"    if (buffer == NULL) {\n"
    r"        setErrorReturn(EGL_BAD_SURFACE, EGL_FALSE);\n"
    r"    }\n", s)
if n != 1:
    sys.exit(f"swapnull.py: expected one swapBuffers in {path}, found {n}")
with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s)
print("swapnull.py: patched", path)
