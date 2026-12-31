#!/usr/bin/env python3
"""glMapBufferRange shows what the GPU wrote (Android 12 and 13).

The OpenGL ES library keeps a copy of each buffer and asks the host for its
content only when the buffer is marked as changed. Two marks are wrong:

- glCopyBufferSubData does not mark the buffer it writes: one that was read
  before kept its old content.
- Reading a part of a buffer marks all of it as known: another part read
  later kept its old content. The whole buffer is fetched now.

Usage: hostmap.py <GL2Encoder.cpp>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1])
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()

EDITS = [
    ("""    ctx->m_glCopyBufferSubData_enc(self, readtarget, writetarget, readoffset, writeoffset, size);
""",
     """    ctx->m_glCopyBufferSubData_enc(self, readtarget, writetarget, readoffset, writeoffset, size);
    ctx->m_state->setBufferHostMapDirty(writeBufferId, true);  // Nestbox
"""),
    ("""        ctx->glMapBufferRangeAEMU(
                ctx, target,
                offset, length,
                access,
                bits);
""",
     """        // Nestbox: all of it, as all of it counts as known from here on.
        ctx->glMapBufferRangeAEMU(
                ctx, target,
                0, buf->m_size,
                access,
                &buf->m_fixedBuffer[0]);
"""),
]
for old, new in EDITS:
    if s.count(old) != 1:
        sys.exit(f"hostmap.py: expected one place in {path}, found {s.count(old)}: {old.splitlines()[0]}")
    s = s.replace(old, new)
with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s)
print("hostmap.py: patched", path)
