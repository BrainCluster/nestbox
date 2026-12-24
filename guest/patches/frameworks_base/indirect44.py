#!/usr/bin/env python3
"""Android 4.4: OpenGL arrays from ordinary Java buffers, for old apps.

Android 1.5 and older let an app pass an ordinary (not direct) buffer to
glVertexPointer and its kin. Later versions still allow it to apps made for
those. In 4.0 getPointer took the array's address; by 4.4 that had moved to
its callers, but not to getDirectBufferPointer: it gets NULL and the call
is dropped, so such a game draws nothing. Take the address there. Dalvik does not move objects, and GLImpl.java keeps the buffer.

Usage: indirect44.py <frameworks/base>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1]) / "core/jni/com_google_android_gles_jni_GLImpl.cpp"
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()

old = """            jint offset;
            buf = getPointer(_env, buffer, &array, &remaining, &offset);
            if (array) {
                releasePointer(_env, array, buf, 0);
            }
            buf = buf + offset;
"""
new = """            jint offset = 0;
            buf = getPointer(_env, buffer, &array, &remaining, &offset);
            if (array) {
                // Nestbox: getPointer no longer does this itself.
                buf = _env->GetPrimitiveArrayCritical(array, (jboolean *) 0);
                releasePointer(_env, array, buf, 0);
            }
            buf = (char *) buf + offset;
"""
if s.count(old) != 1:
    sys.exit(f"indirect44.py: expected one match in {path}:\n{old}")
with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s.replace(old, new))
print("indirect44.py: patched", path)
