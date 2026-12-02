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
in Android 9; in Android 5.1 the mode table is a header, card E5; Android
4.4's table, the same header, has su at 06755 already, card E4).
"""
import sys
from pathlib import Path

ALLOWED = (
    "#include <private/android_filesystem_config.h>\n"
    "#include <sys/system_properties.h>\n"
    "\n"
    "/* Nestbox (card R7): apps may use su when the user allowed it. */\n"
    "static int nestbox_su_allowed(void) {\n"
    "    char v[PROP_VALUE_MAX] = \"\";\n"
    "    __system_property_get(\"ro.boot.nestbox.su\", v);\n"
    "    return strcmp(v, \"1\") == 0;\n"
    "}\n"
)

# Per file: the places it may be (first found wins), and the edits; each
# edit is a list of (old, new) alternatives, one of which must match once.
EDITS = [
    (["system/extras/su/su.c", "system/extras/su/su.cpp"], [
        [("#include <private/android_filesystem_config.h>\n", ALLOWED)],
        [
            # Android 7.1 and 9
            ("    if (current_uid != AID_ROOT && current_uid != AID_SHELL) error(1, 0, \"not allowed\");\n",
             "    if (current_uid != AID_ROOT && current_uid != AID_SHELL && !nestbox_su_allowed())\n"
             "        error(1, 0, \"not allowed\");\n"),
            # Android 5.1
            ("    if (myuid != AID_ROOT && myuid != AID_SHELL) {\n",
             "    if (myuid != AID_ROOT && myuid != AID_SHELL && !nestbox_su_allowed()) {\n"),
        ],
    ]),
    (["system/core/libcutils/fs_config.c", "system/core/libcutils/fs_config.cpp",
      "system/core/include/private/android_filesystem_config.h"], [
        [('    { 04750, AID_ROOT,      AID_SHELL,     0, "system/xbin/su" },\n',
          '    { 06755, AID_ROOT,      AID_SHELL,     0, "system/xbin/su" },\n'),
         # Android 4.4: already set-user-ID and open to all.
         ('    { 06755, AID_ROOT,      AID_ROOT,      0, "system/xbin/su" },\n',
          '    { 06755, AID_ROOT,      AID_ROOT,      0, "system/xbin/su" },\n')],
    ]),
]


def main() -> None:
    aosp = Path(sys.argv[1])
    for places, edits in EDITS:
        found = [aosp / p for p in places if (aosp / p).exists()]
        if not found:
            sys.exit(f"su.py: none of {places} exists")
        f = found[0]
        s = f.read_text(encoding="utf-8")
        for alternatives in edits:
            for old, new in alternatives:
                if s.count(old) == 1:
                    s = s.replace(old, new)
                    break
            else:
                sys.exit(f"su.py: expected text not found once in {f}: {alternatives[0][0][:60]!r}")
        f.write_text(s, encoding="utf-8")
        print(f"su.py: patched {f.relative_to(aosp)}")


if __name__ == "__main__":
    main()
