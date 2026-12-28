#!/usr/bin/env python3
"""H.264 Main and High profile video on Android 4.4 and 5.1.

Their software decoder (on2) knows the Baseline profile only: real phones
decode H.264 in hardware. Android 6 replaced it with libavc. This takes
libavc (Android 7.1.2's, fetched by build.sh into external/libavc) and Android
6's component for it (avcdec/ next to this script), and makes them
OMX.google.h264.decoder.

Usage: avcdec.py <AOSP tree> 4|5
"""
import re
import shutil
import sys
from pathlib import Path

tree, version = Path(sys.argv[1]), sys.argv[2]
stagefright = tree / "frameworks/av/media/libstagefright"
libavc = tree / "external/libavc"


def edit(path: Path, *pairs) -> None:
    s = path.read_bytes().decode("utf-8")
    for old, new in pairs:
        if s.count(old) != 1:
            sys.exit(f"avcdec.py: {path} is not as expected: {old!r}")
        s = s.replace(old, new)
    path.write_bytes(s.encode("utf-8"))
    print("avcdec.py: patched", path)


# The decoder only: the encoder stays Android's own.
edit(libavc / "Android.mk", ("# encoder\ninclude $(LOCAL_PATH)/encoder.mk\n", ""))
if version == "4":
    # 4.4's build has no LOCAL_..._arm variables; this product is arm only.
    mk = libavc / "decoder.arm.mk"
    s, n = re.subn(r"(?m)^(LOCAL_(?:SRC_FILES|C_INCLUDES|CFLAGS))_arm \+=", r"\1 +=", mk.read_text())
    if n != 3:
        sys.exit(f"avcdec.py: {mk} is not as expected")
    mk.write_text(s)
    # Nor the security event log its error paths write to.
    calls = 0
    for c in sorted((libavc / "decoder").glob("*.c")) + sorted((libavc / "common").glob("*.c")):
        s, n = re.subn(rb"\bandroid_errorWriteLog\([^;]*\);", b";", c.read_bytes())
        if n:
            c.write_bytes(s)
            calls += n
    if not calls:
        sys.exit("avcdec.py: no android_errorWriteLog in libavc")

dst = stagefright / "codecs/avcdec"
shutil.rmtree(dst, ignore_errors=True)
shutil.copytree(Path(__file__).resolve().parent / "avcdec", dst)

edit(stagefright / "omx/SoftOMXPlugin.cpp",
     ('{ "OMX.google.h264.decoder", "h264dec", "video_decoder.avc" }',
      '{ "OMX.google.h264.decoder", "avcdec", "video_decoder.avc" }'))
if version == "4":
    # The list of profiles a decoder knows was always empty (fixed in 5.0):
    # apps that ask before they play saw none.
    edit(stagefright / "omx/SoftVideoDecoderOMXComponent.cpp",
         ("            if (index >= mNumProfileLevels) {",
          "            if (profileLevel->nProfileIndex >= mNumProfileLevels) {"),
         ("mProfileLevels[index].mProfile", "mProfileLevels[profileLevel->nProfileIndex].mProfile"),
         ("mProfileLevels[index].mLevel", "mProfileLevels[profileLevel->nProfileIndex].mLevel"))
