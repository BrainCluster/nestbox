#!/usr/bin/env python3
"""Android 4.4's GL pipe stream reads only what is still missing (card E4).

In 4.4's goldfish GL libraries, QemuPipeStream::readFully loops until the
reply is complete but asks every read() for the whole length again
instead of the rest. On the emulator a reply always arrives in one read,
so the bug never shows. Nestbox's pipe is a socket to the renderer, where
a reply can arrive in pieces: after a short read the next read takes
bytes of the following reply too (and may write past the buffer), the
stream loses its place and contexts, surfaces and values go wrong
(EGL_BAD_ALLOC, EGL_BAD_CONTEXT, crashing apps). Later versions read the
rest; so does this.

Usage: pipestream44.py <device/generic/goldfish>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1]) / "opengl/system/OpenglSystemCommon/QemuPipeStream.cpp"
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()

old = "ssize_t stat = ::read(m_sock, (char *)(buf) + len - res, len);"
new = "ssize_t stat = ::read(m_sock, (char *)(buf) + len - res, res);"
if s.count(old) != 1:
    sys.exit(f"pipestream44.py: expected one match in {path}:\n{old}")
s = s.replace(old, new)

with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s)
