#!/usr/bin/env python3
"""Android 14 installs apps made for versions before 6.0.

Its package manager refuses them (INSTALL_FAILED_DEPRECATED_SDK_VERSION)
unless the installer may pass a flag, which an app store or the file manager
in the guest may not. Old apps run as well as on Android 13, and they are
what many people use Nestbox for. Android still says, at the first start,
that the app was made for an older version.

Usage: oldapps.py <frameworks/base>
"""
import sys
from pathlib import Path

OLD = """        boolean bypassLowTargetSdkBlock =
                ((installFlags & PackageManager.INSTALL_BYPASS_LOW_TARGET_SDK_BLOCK) != 0);
"""
NEW = """        // Nestbox: always bypassed.
        boolean bypassLowTargetSdkBlock = true;
"""


def main():
    path = Path(sys.argv[1]) / "services/core/java/com/android/server/pm/InstallPackageHelper.java"
    s = path.read_bytes().decode("utf-8")
    if s.count(OLD) != 1:
        sys.exit(f"oldapps.py: {path} is not as expected")
    path.write_bytes(s.replace(OLD, NEW).encode("utf-8"))
    print("oldapps.py: patched", path)


if __name__ == "__main__":
    main()
