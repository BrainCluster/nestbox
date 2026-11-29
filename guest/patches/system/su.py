"""Root for guest apps, behind the virtual phone's setting (card R7,
docs/specs/rom-build.md section 7).

AOSP's su (system/extras/su, in userdebug builds) only lets root and
shell use it, and fs_config makes it 04750 root:shell. Here:

- su also lets any user in when ro.boot.nestbox.su is 1, which nb-run puts
  on the kernel command line for `--su` (the app's "Root access for apps"
  setting); without it nb-run hides /system/xbin/su altogether;
- /system/xbin/su is 06755, so apps can run it. Nestbox's shim applies
  the set-user-ID bit on exec (syscalls.md section 5).

Usage: su.py AOSP (clean checkouts of both files: .c in Android 7.1, .cpp
in Android 9).
"""
import sys
from pathlib import Path

EDITS = {
    "system/extras/su/su.c": [
        ("#include <private/android_filesystem_config.h>\n",
         "#include <private/android_filesystem_config.h>\n"
         "#include <sys/system_properties.h>\n"
         "\n"
         "/* Nestbox (card R7): apps may use su when the user allowed it. */\n"
         "static int nestbox_su_allowed(void) {\n"
         "    char v[PROP_VALUE_MAX] = \"\";\n"
         "    __system_property_get(\"ro.boot.nestbox.su\", v);\n"
         "    return strcmp(v, \"1\") == 0;\n"
         "}\n"),
        ("    if (current_uid != AID_ROOT && current_uid != AID_SHELL) error(1, 0, \"not allowed\");\n",
         "    if (current_uid != AID_ROOT && current_uid != AID_SHELL && !nestbox_su_allowed())\n"
         "        error(1, 0, \"not allowed\");\n"),
    ],
    "system/core/libcutils/fs_config.c": [
        ('    { 04750, AID_ROOT,      AID_SHELL,     0, "system/xbin/su" },\n',
         '    { 06755, AID_ROOT,      AID_SHELL,     0, "system/xbin/su" },\n'),
    ],
}


def main() -> None:
    aosp = Path(sys.argv[1])
    for rel, edits in EDITS.items():
        f = aosp / rel
        # Android 9 has the same code in C++ files (su.cpp, fs_config.cpp).
        if not f.exists():
            f = aosp / (rel + "pp")
        s = f.read_text(encoding="utf-8")
        for old, new in edits:
            if s.count(old) != 1:
                sys.exit(f"su.py: expected text not found once in {rel}: {old[:60]!r}")
            s = s.replace(old, new)
        f.write_text(s, encoding="utf-8")
        print(f"su.py: patched {rel}")


if __name__ == "__main__":
    main()
