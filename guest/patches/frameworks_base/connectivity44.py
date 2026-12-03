#!/usr/bin/env python3
"""Android 4.4's ConnectivityService: Nestbox's network as Wi-Fi, and never
null for Wi-Fi or mobile (card E4).

The overlay lists Wi-Fi ("wifi,1,1,...": only a type whose radio is its own
can be the default network) and the tracker made for the Wi-Fi radio is
the Ethernet one, which gives eth0 Nestbox's configuration and reports
TYPE_WIFI (ethernet44.py). The ROM's WifiService stays (apps that ask it
find Wi-Fi off); its WifiStateTracker is not made.

Apps of 4.4's time call getNetworkInfo(TYPE_WIFI) and
getNetworkInfo(TYPE_MOBILE) and use the result without a null check
(Where's My Water: wifi, then mobile): every phone of the time had both.
Nestbox's 4.4 ROM has a Wi-Fi network (ethernet44.py) but no mobile one,
so for a type without a tracker this returns a NetworkInfo that is not
connected and not available, as a phone with its radio off would report.
isNetworkSupported() and getAllNetworkInfo() still tell the truth.

Usage: connectivity44.py <frameworks/base>
"""
import sys
from pathlib import Path

path = Path(sys.argv[1]) / "services/java/com/android/server/ConnectivityService.java"
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()


def replace(old: str, new: str) -> None:
    global s
    if s.count(old) != 1:
        sys.exit(f"connectivity44.py: expected one match in {path}:\n{old}")
    s = s.replace(old, new)


replace(
    """            final NetworkStateTracker tracker = mNetTrackers[networkType];
            if (tracker != null) {
                info = getFilteredNetworkInfo(tracker, uid);
            }
        }
        return info;
""",
    """            final NetworkStateTracker tracker = mNetTrackers[networkType];
            if (tracker != null) {
                info = getFilteredNetworkInfo(tracker, uid);
            } else if (networkType == TYPE_WIFI || networkType == TYPE_MOBILE) {
                // Nestbox (card E4): not connected, not available; never null.
                info = new NetworkInfo(networkType, 0,
                        ConnectivityManager.getNetworkTypeName(networkType), "");
            }
        }
        return info;
""",
)

replace(
    """                case TYPE_WIFI:
                    return new WifiStateTracker(targetNetworkType, config.name);
""",
    """                case TYPE_WIFI:
                    // Nestbox (card E4): the Wi-Fi network is eth0.
                    return EthernetDataTracker.getInstance();
""",
)

with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s)
print("connectivity44.py: patched", path)
