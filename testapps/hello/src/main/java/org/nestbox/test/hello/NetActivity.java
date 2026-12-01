package org.nestbox.test.hello;

import android.app.Activity;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.NetworkInfo;
import android.os.Bundle;
import android.util.Log;

import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.util.Collections;

/**
 * Logs what an app sees of the network (tag NestboxNetTest): every
 * interface from Java's NetworkInterface (lines "if NAME index N up U mac
 * M addrs [...]"), then the active network ("active TYPE connected C"), and
 * "done". An exception is logged as "error ...".
 */
public class NetActivity extends Activity {
    static final String TAG = "NestboxNetTest";

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        try {
            for (NetworkInterface i : Collections.list(NetworkInterface.getNetworkInterfaces())) {
                StringBuilder mac = new StringBuilder();
                byte[] hw = i.getHardwareAddress();
                if (hw != null) {
                    for (byte b : hw) {
                        if (mac.length() > 0) mac.append(':');
                        mac.append(String.format("%02x", b & 0xff));
                    }
                }
                StringBuilder addrs = new StringBuilder();
                for (InterfaceAddress a : i.getInterfaceAddresses()) {
                    if (addrs.length() > 0) addrs.append(' ');
                    addrs.append(a.getAddress().getHostAddress()).append('/').append(a.getNetworkPrefixLength());
                }
                Log.i(TAG, "if " + i.getName() + " index " + i.getIndex() + " up " + i.isUp()
                        + " mac " + mac + " addrs [" + addrs + "]");
            }
        } catch (Exception e) {
            Log.i(TAG, "error " + e);
        }
        ConnectivityManager cm = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        NetworkInfo n = cm.getActiveNetworkInfo();
        Log.i(TAG, n == null ? "active none" : "active " + n.getTypeName() + " connected " + n.isConnected());
        Log.i(TAG, "done");
        finish();
    }
}
