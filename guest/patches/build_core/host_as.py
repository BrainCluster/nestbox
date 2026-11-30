#!/usr/bin/env python3
"""Android 5's host clang compiles with -no-integrated-as and so runs the
build machine's `as`. Ubuntu 18.04's (binutils 2.30) emits relaxed GOT
relocations (R_386_GOT32X, "reloc 43") that the tree's 2011 prebuilt
linker rejects ("unsupported reloc 43", card E5). Make clang use the
prebuilt toolchain's assembler, as its linker flags already do (-B).
Argument: the tree's build/ directory."""
import sys
from pathlib import Path

mk = Path(sys.argv[1]) / "core" / "clang" / "HOST_x86_common.mk"
text = mk.read_text()
bin_dir = "-B$($(clang_2nd_arch_prefix)HOST_TOOLCHAIN_FOR_CLANG)/x86_64-linux/bin"
old = "CLANG_CONFIG_x86_LINUX_HOST_EXTRA_CFLAGS := \\\n"
new = old + f"  {bin_dir} \\\n"
old_as = "CLANG_CONFIG_x86_LINUX_HOST_EXTRA_ASFLAGS := \\\n"
new_as = old_as + f"  {bin_dir} \\\n"
if new not in text:
    if old not in text or old_as not in text:
        sys.exit(f"host_as.py: {mk}: the host clang flags were not found")
    text = text.replace(old, new).replace(old_as, new_as)
    mk.write_text(text)
print("host_as.py: host clang uses the prebuilt assembler")
