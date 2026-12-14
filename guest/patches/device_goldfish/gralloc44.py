#!/usr/bin/env python3
"""Android 4.4's gralloc: buffers the GPU draws and the CPU reads.

4.4's SurfaceFlinger takes screenshots (Recents thumbnails, `screencap`)
by drawing into a buffer allocated SW_READ_OFTEN | SW_WRITE_OFTEN |
HW_RENDER | HW_TEXTURE, then reading it on the CPU. 4.4's goldfish
gralloc refuses that allocation ("Mismatched usage flags": no buffer
written by both the CPU and the GPU), so with GPU rendering every
screenshot failed and Recents had no thumbnails. Allowing the allocation
is not enough: 4.4's gralloc_lock never copies the renderer's pixels to
guest memory, so a CPU read would see zeros.

5.1's goldfish gralloc drops the check and reads the color buffer back
when a buffer allocated SW_READ and HW_RENDER is locked ("screen capture
mode"). This does the same (a buffer only the CPU writes already holds
its pixels in guest memory), in the buffer's own pixel format.

The buffer also has to survive its hand-over. SurfaceFlinger allocates a
buffer for a consumer in another process (a screenshot's, an app's
SurfaceTexture), sends it, and frees its own reference once the receiver
has registered it. The receiver's rcOpenColorBuffer has no reply, so it
stayed in that process's stream while SurfaceFlinger's close reached the
renderer first and destroyed the buffer ("openColorBuffer cb handle ...
not found"; SurfaceFlinger's framebuffer of it was incomplete). Register
now waits for the renderer, as rcOpenColorBuffer2 does from 5.1 on.

Usage: gralloc44.py <device/generic/goldfish>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1]) / "opengl/system/gralloc/gralloc.cpp"
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()


def fix(old: str, new: str) -> None:
    global s
    if s.count(old) != 1:
        sys.exit(f"gralloc44.py: expected one match in {path}:\n{old}")
    s = s.replace(old, new)


fix("""    bool hw_write = (usage & GRALLOC_USAGE_HW_RENDER);
    if (hw_write && sw_write) {
        ALOGE("gralloc_alloc: Mismatched usage flags: %d x %d, usage %x",
                w, h, usage);
        return -EINVAL;
    }
""", """    // Nestbox: allowed, as in later releases; gralloc_lock reads the
    // renderer's pixels back for the CPU (SurfaceFlinger's screenshots).
""")

fix("""            return -EBUSY;
        }

    }
""", """            return -EBUSY;
        }

        // Nestbox: the GPU draws into the renderer's copy; bring it to
        // guest memory for a CPU read, as later releases do.
        if (sw_read && cpu_addr && (cb->usage & GRALLOC_USAGE_HW_RENDER)) {
            rcEnc->rcReadColorBuffer(rcEnc, cb->hostHandle, 0, 0,
                                     cb->width, cb->height,
                                     cb->glFormat, cb->glType, cpu_addr);
        }
    }
""")

fix("""        rcEnc->rcOpenColorBuffer(rcEnc, cb->hostHandle);
    }
""", """        rcEnc->rcOpenColorBuffer(rcEnc, cb->hostHandle);
        // Nestbox: wait until the renderer has the reference (any call with
        // a reply flushes the stream; later releases use rcOpenColorBuffer2).
        rcEnc->rcGetRendererVersion(rcEnc);
    }
""")

with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s)
print("gralloc44.py: patched", path)
