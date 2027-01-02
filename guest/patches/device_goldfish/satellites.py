#!/usr/bin/env python3
"""The satellites of a GPS fix are used for it (Android 11 to 15).

The emulator's GNSS service lists eight satellites with each fix, but only
says that it knows their frequency. Apps that count the satellites in use
found none. They have all four flags now: ephemeris, almanac, used, frequency.

nb-run patches the ROMs built without this at boot (GNSS_PATCHES).

Usage: satellites.py <gnss_hw_listener.cpp | GnssHwListener.cpp (Android 14, 15)>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1])
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()

OLD, NEW = ("HAS_CARRIER_FREQUENCY | 0;", "HAS_CARRIER_FREQUENCY | 7;  // Nestbox")
if path.name == "GnssHwListener.cpp":
    OLD, NEW = ("GnssSvFlags::HAS_CARRIER_FREQUENCY);", "GnssSvFlags::HAS_CARRIER_FREQUENCY) | 7;  // Nestbox")
if s.count(OLD) != 1:
    sys.exit(f"satellites.py: expected one place in {path}, found {s.count(OLD)}")
with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s.replace(OLD, NEW))
print("satellites.py: patched", path)
