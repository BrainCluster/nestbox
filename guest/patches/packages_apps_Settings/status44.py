#!/usr/bin/env python3
"""Android 4.4's Settings status screen without a phone (card E4).

"About phone > Status" (Status.java) runs in the process
com.android.phone and asks PhoneFactory for the phone before it checks
whether the device is Wi-Fi only. Only TeleService makes that phone, and
Nestbox's 4.4 ROM has no TeleService: the screen crashed ("PhoneFactory.
getDefaultPhone must be called from Looper thread"). Here it asks only
when the device has mobile data; otherwise it leaves out the phone
entries, as it already did for Wi-Fi-only devices.

It also runs in Settings' own process: without TeleService the process
com.android.phone is TelephonyProvider's, with the radio uid, which Settings
(the system uid) joins, and TeleService gave that uid its permissions
(ConnectivityService refused ACCESS_NETWORK_STATE). The process was only
there for the phone object.

Usage: status44.py <packages/apps/Settings> (clean checkouts of Status.java
and AndroidManifest.xml)
"""
import sys
from pathlib import Path

path = Path(sys.argv[1]) / "src/com/android/settings/deviceinfo/Status.java"
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()

old = "        if (UserHandle.myUserId() == UserHandle.USER_OWNER) {\n            mPhone = PhoneFactory.getDefaultPhone();"
new = ("        // Nestbox (card E4): no phone without TeleService.\n"
       "        if (UserHandle.myUserId() == UserHandle.USER_OWNER\n"
       "                && !Utils.isWifiOnly(getApplicationContext())) {\n"
       "            mPhone = PhoneFactory.getDefaultPhone();")
if s.count(old) != 1:
    sys.exit(f"status44.py: expected one match in {path}")
s = s.replace(old, new)

with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s)
print(f"status44.py: patched {path}")

path = Path(sys.argv[1]) / "AndroidManifest.xml"
with open(path, encoding="utf-8", newline="") as f:
    s = f.read()

old = ('        <activity android:name=".deviceinfo.Status"\n'
       '                android:label="@string/device_status_activity_title"\n'
       '                android:theme="@android:style/Theme.Holo.DialogWhenLarge"\n'
       '                android:process="com.android.phone">')
new = ('        <!-- Nestbox (card E4): in Settings\' process, there is no Phone object. -->\n'
       '        <activity android:name=".deviceinfo.Status"\n'
       '                android:label="@string/device_status_activity_title"\n'
       '                android:theme="@android:style/Theme.Holo.DialogWhenLarge">')
if s.count(old) != 1:
    sys.exit(f"status44.py: expected one match in {path}")
s = s.replace(old, new)

with open(path, "w", encoding="utf-8", newline="") as f:
    f.write(s)
print(f"status44.py: patched {path}")
