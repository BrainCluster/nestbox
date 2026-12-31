#!/usr/bin/env python3
"""A destroyed GL context that is current goes away (Android 9).

eglDestroyContext leaves a context that is current for the next
eglMakeCurrent to destroy. Android 9's eglMakeCurrent calls
eglDestroyContext again while the context still counts as current: it is
marked once more, forgotten, and never destroyed on the host. system_server
makes and destroys one for the starting window of each app, so each app
start kept about 21 MB of GPU memory until the guest stopped. Later
releases clear the mark first.

Usage: deadcontext.py <egl.cpp>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1])
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()

OLD = """            tInfo->currentContext = 0;
            eglDestroyContext(dpy, prevCtx);
"""
NEW = """            tInfo->currentContext = 0;
            prevCtx->flags &= ~EGLContext_t::IS_CURRENT;  // Nestbox
            eglDestroyContext(dpy, prevCtx);
"""
if s.count(OLD) != 1:
    sys.exit(f"deadcontext.py: expected one place in {path}, found {s.count(OLD)}")
with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s.replace(OLD, NEW))
print("deadcontext.py: patched", path)
