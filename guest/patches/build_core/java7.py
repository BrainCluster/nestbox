#!/usr/bin/env python3
"""Android 5's build checks for Java 7 with `grep '^java .*1.7'` (Android
4.4's for Java 6 with `grep '^java .*1.6'`), which matches Oracle's and
older OpenJDK's `java version "1.7..."` but not the `openjdk version
"1.7..."` that current OpenJDK builds (Azul's, cards E5 and E4) print.
Accept both. Android 4.4 also refuses OpenJDK altogether; that check goes. Arguments: the tree's build/ directory, and the Java version
the tree wants (7 by default; 6 for Android 4.4)."""
import sys
from pathlib import Path

mk = Path(sys.argv[1]) / "core" / "main.mk"
v = sys.argv[2] if len(sys.argv) > 2 else "7"
text = mk.read_text()
old = "grep '^java .*[ \"]1\\." + v
new = "grep -E '^(java|openjdk) .*[ \"]1\\." + v
if new not in text:
    if old not in text:
        sys.exit(f"java7.py: {mk}: the Java {v} check was not found")
    text = text.replace(old, new)
# Android 4.4 also refuses every OpenJDK ("only Sun/Oracle JDK is
# supported"); Oracle's Java 6 is not freely available any more.
vendor_old = "ifneq ($(shell java -version 2>&1 | grep -i openjdk),)"
vendor_new = "ifneq ($(NESTBOX_REFUSE_OPENJDK),)"
if vendor_old in text:
    text = text.replace(vendor_old, vendor_new)
mk.write_text(text)
print(f"java7.py: main.mk accepts OpenJDK {v}")
