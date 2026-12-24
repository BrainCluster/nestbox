#!/usr/bin/env python3
"""Android 4.4's GL encoders: a vertex array enabled but never described.

The encoders keep each vertex array's state in memory they do not clear,
and copy an enabled array's data at every draw whatever its address is: an
app that enables an array and never says where its data is crashes. Clear
the state, and send nothing for an array without data. The renderer leaves
such an array out of the draw.

Usage: arrays44.py <device/generic/goldfish>
"""
import sys
from pathlib import Path

system = Path(sys.argv[1]) / "opengl"
SKIP = """            // Nestbox: enabled, but the app gave no data.
            if (state->bufferObject == 0 && state->data == NULL) continue;

"""


def fix(name: str, old: str, new: str) -> None:
    path = system / name
    with open(path, encoding="utf-8", newline="") as f:
        s = f.read()
    if s.count(old) != 1:
        sys.exit(f"arrays44.py: expected one match in {path}:\n{old}")
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(s.replace(old, new))
    print("arrays44.py: patched", path)


line = "    m_states = new VertexAttribState[m_nLocations];\n"
fix("shared/OpenglCodecCommon/GLClientState.cpp", line,
    line + "    memset(m_states, 0, m_nLocations * sizeof(*m_states));  // Nestbox\n")
line = "            unsigned int datalen = state->elementSize * count;\n"
fix("system/GLESv1_enc/GLEncoder.cpp", line, SKIP + line)
fix("system/GLESv2_enc/GL2Encoder.cpp", line, SKIP + line)
