#!/usr/bin/env python3
"""Android 4.4's build stops unless make is version 3.81 or 3.82. Neither
works on the build machine (Ubuntu 18.04, card E4): built from source
against its glibc, make 3.82 crashed in `lunch`. Ubuntu's make 4.1 builds
the tree; this lets it through. Argument: the tree's build/ directory."""
import sys
from pathlib import Path

mk = Path(sys.argv[1]) / "core" / "main.mk"
text = mk.read_text()
old = '$(error stopping)\nendif\nendif\nendif\n\n# Absolute path of the present working direcotry.'
new = ('$(warning (Nestbox: make 4 is used for Android 4.4, guest/patches/build_core/make4.py))\n'
       'endif\nendif\nendif\n\n# Absolute path of the present working direcotry.')
if new not in text:
    if old not in text:
        sys.exit(f"make4.py: {mk}: the make version check was not found")
    text = text.replace(old, new)
    mk.write_text(text)
print("make4.py: main.mk accepts make 4")
