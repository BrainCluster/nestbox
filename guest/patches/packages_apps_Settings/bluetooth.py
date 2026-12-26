#!/usr/bin/env python3
"""Settings' Bluetooth screens without a Bluetooth adapter.

The guest has no Bluetooth, and an app may still open the system's Bluetooth
settings. AOSP's Settings then used the adapter that is not there and
crashed: Android 5.1 and 7.1 on leaving the screen, Android 9, 12 and 13 on
opening "Connected devices" (Android 11 checks for it). Here they check too,
and the screen shows what there is.

Usage: bluetooth.py <packages/apps/Settings> <5|9|12> (5 also for Android
7.1, 12 also for 13; clean checkouts of the files in PATCHES)
"""
import sys
from pathlib import Path

SRC = "src/com/android/settings/"
NOTE = "        // Nestbox: the guest has no Bluetooth.\n"


def guard(signature: str, condition: str):
    """The method |signature| returns at once if |condition|."""
    old = f"    {signature} {{\n"
    return old, f"{old}{NOTE}        if ({condition}) return;\n"


PATCHES = {
    "5": {
        "bluetooth/BluetoothSettings.java": [(
            "        mLocalAdapter.setScanMode(BluetoothAdapter.SCAN_MODE_CONNECTABLE);\n",
            NOTE +
            "        if (mLocalAdapter != null) {\n"
            "            mLocalAdapter.setScanMode(BluetoothAdapter.SCAN_MODE_CONNECTABLE);\n"
            "        }\n")],
    },
    "9": {
        "bluetooth/BluetoothDeviceUpdater.java": [
            guard("public void registerCallback()", "mLocalManager == null"),
            guard("public void unregisterCallback()", "mLocalManager == null"),
            guard("public void forceUpdate()", "mLocalManager == null")],
        "connecteddevice/AvailableMediaDeviceGroupController.java": [
            guard("public void onStart()", "mLocalBluetoothManager == null"),
            guard("public void onStop()", "mLocalBluetoothManager == null")],
        # Its USB part has no list to show the cable in either.
        "connecteddevice/ConnectedDeviceGroupController.java": [
            guard("public void onStart()", "!isAvailable()"),
            guard("public void onStop()", "!isAvailable()")],
        "connecteddevice/DiscoverableFooterPreferenceController.java": [
            guard("public void onResume()", "mLocalManager == null"),
            guard("public void onPause()", "mLocalManager == null")],
    },
    "12": {
        "bluetooth/SavedBluetoothDeviceUpdater.java": [
            guard("public void forceUpdate()", "mBluetoothAdapter == null")],
    },
}


def main() -> None:
    for name, changes in PATCHES[sys.argv[2]].items():
        path = Path(sys.argv[1]) / SRC / name
        with open(path, encoding="utf-8", newline="") as f:
            s = f.read()
        for old, new in changes:
            if s.count(old) != 1:
                sys.exit(f"bluetooth.py: expected one match in {path}: {old.strip()}")
            s = s.replace(old, new)
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(s)
        print(f"bluetooth.py: patched {path}")


main()
