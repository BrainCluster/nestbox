#!/usr/bin/env python3
"""The guest's GL encoders (Android 4.4, 5.1, 7.1): four calls that a
driver answers and they do not.

- glDrawArrays with a negative count is GL_INVALID_VALUE. The encoders
  copied that many vertices, as an unsigned number, until the app crashed.
- glDeleteBuffers unbinds a buffer that is bound. The encoders went on using
  the deleted name, and its data once the name was given out again.
- glDrawElements with neither an index buffer nor a pointer draws nothing.
  The encoders read the indices at address 0.
- glDrawElements with a count of 0 draws nothing. The encoders looked for
  the lowest and highest index, found none, and copied the vertex before
  the first one: a crash when that memory is not mapped.

Later releases fixed some of these; what is fixed is left alone.

Usage: encoders.py <GLEncoder.cpp> <GL2Encoder.cpp>
"""
import re
import sys

COUNT = "    SET_ERROR_IF(count < 0, GL_INVALID_VALUE);  // Nestbox\n"
DELETE = "        ctx->m_shared->deleteBufferData(buffers[i]);\n"
INDICES = """    if (count >= 0 && indices == NULL && ctx->m_state->currentIndexVbo() == 0) {
        ALOGE("glDrawElements: no indices - ignoring\\n");  // Nestbox
        return;
    }
    if (count == 0) return;  // Nestbox
"""
UNBIND = """        // Nestbox: a deleted buffer is not bound any more.
        if (ctx->m_state->currentArrayVbo() == buffers[i])
            ctx->m_state->bindBuffer(GL_ARRAY_BUFFER, 0);
        if (ctx->m_state->currentIndexVbo() == buffers[i])
            ctx->m_state->bindBuffer(GL_ELEMENT_ARRAY_BUFFER, 0);
"""

for path, cls in zip(sys.argv[1:3], ("GLEncoder", "GL2Encoder")):
    with open(path, encoding="utf-8", newline="") as f:
        s = f.read()
    draw = re.search(r"void %s::s_glDrawArrays\(.*?\n}\n" % cls, s, re.S)
    first = f"    {cls} *ctx = ({cls} *)self;\n"
    elements = re.search(r"void %s::s_glDrawElements\(.*?\n}\n" % cls, s, re.S)
    if not draw or draw[0].count(first) != 1 or not elements or elements[0].count(first) != 1 or s.count(DELETE) != 1:
        sys.exit(f"encoders.py: {path} is not as expected")
    s = s.replace(elements[0], elements[0].replace(first, first + INDICES))
    done = ["glDrawElements"]
    if not re.search(r"SET_ERROR_IF\(count ?< ?0", draw[0]):
        s = s.replace(draw[0], draw[0].replace(first, first + COUNT))
        done.append("glDrawArrays")
    if "unBindBuffer(buffers[i])" not in s:
        s = s.replace(DELETE, DELETE + UNBIND)
        done.append("glDeleteBuffers")
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(s)
    print("encoders.py:", ", ".join(done), "in", path)
