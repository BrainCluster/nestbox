#!/usr/bin/env python3
"""TelephonyManager.getDeviceId() without a phone (Android 4.4, 5.1, 7.1).

These ROMs have no phone app, so getDeviceId() returned null, as on a Wi-Fi
tablet. Many older games take a number for granted (new String(null), a null
string given to native code) and crash at their start. An app that holds
READ_PHONE_STATE now gets a number made from the container's ANDROID_ID: 15
digits like an IMEI, with a right check digit, and starting with 00, the
prefix of test numbers, so it is never a real phone's. Without the permission
the answer is null as before.

Usage: deviceid.py <frameworks/base>
"""
import re
import sys
from pathlib import Path

NUMBER = """
    /** Nestbox: the number for apps when there is no phone. */
    private String nestboxDeviceId() {
        if (mContext == null || mContext.checkCallingOrSelfPermission(
                android.Manifest.permission.READ_PHONE_STATE)
                != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            return null;
        }
        String id = android.provider.Settings.Secure.getString(mContext.getContentResolver(),
                android.provider.Settings.Secure.ANDROID_ID);
        long rest;
        try {
            rest = new java.math.BigInteger(id, 16)
                    .mod(java.math.BigInteger.valueOf(1000000000000L)).longValue();
        } catch (RuntimeException e) {  // no ANDROID_ID yet
            rest = 0;
        }
        char[] digits = new char[15];
        int sum = 0;
        for (int i = 13; i >= 0; i--) {
            int d = (int) (rest % 10);
            rest /= 10;
            digits[i] = (char) ('0' + d);
            int twice = (i & 1) == 1 ? 2 * d : d;
            sum += twice / 10 + twice % 10;
        }
        digits[14] = (char) ('0' + (10 - sum % 10) % 10);
        return new String(digits);
    }
"""
PLAIN = "    public String getDeviceId() {\n"
SLOT = "    public String getDeviceId(int slotId) {\n"

path = Path(sys.argv[1]) / "telephony/java/android/telephony/TelephonyManager.java"
s = path.read_bytes().decode("utf-8")
if s.count(PLAIN) != 1 or s.count(SLOT) > 1 or not re.search(r"private final Context mContext;", s):
    sys.exit(f"deviceid.py: {path} is not as expected")
s = s.replace(PLAIN, PLAIN + """        String id = phoneDeviceId();
        return id != null ? id : nestboxDeviceId();
    }
""" + NUMBER + """
    private String phoneDeviceId() {
""")
if SLOT in s:
    s = s.replace(SLOT, SLOT + """        String id = phoneDeviceId(slotId);
        return id != null || slotId != 0 ? id : nestboxDeviceId();
    }

    private String phoneDeviceId(int slotId) {
""")
path.write_bytes(s.encode("utf-8"))
print("deviceid.py: patched", path)
