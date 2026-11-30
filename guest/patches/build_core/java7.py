#!/usr/bin/env python3
"""Android 5's build checks for Java 7 with `grep '^java .*1.7'`, which
matches Oracle's and older OpenJDK's `java version "1.7..."` but not the
`openjdk version "1.7..."` that current OpenJDK 7 builds (Azul's, card E5)
print. Accept both. Argument: the tree's build/ directory."""
import sys
from pathlib import Path

mk = Path(sys.argv[1]) / "core" / "main.mk"
text = mk.read_text()
old = "grep '^java .*[ \"]1\\.7"
new = "grep -E '^(java|openjdk) .*[ \"]1\\.7"
if new not in text:
    if old not in text:
        sys.exit(f"java7.py: {mk}: the Java 7 check was not found")
    text = text.replace(old, new)
    mk.write_text(text)
print("java7.py: main.mk accepts OpenJDK 7's version string")
