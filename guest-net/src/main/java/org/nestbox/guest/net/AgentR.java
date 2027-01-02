package org.nestbox.guest.net;

import android.content.Context;
import android.net.LinkProperties;
import android.net.NetworkAgent;
import android.net.NetworkAgentConfig;
import android.net.NetworkCapabilities;
import android.net.TransportInfo;
import android.net.wifi.WifiConfiguration;
import android.net.wifi.WifiInfo;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.HandlerThread;
import android.util.Log;

/** The network agent of Android 11 and later (NetApp starts it by its name). */
final class AgentR extends NetworkAgent {
    /** The name of the guest's Wi-Fi network, as the system shows it. */
    private static final String SSID = "Nestbox";

    /** The saved network's number; -1: not saved yet. */
    private static int saved = -1;

    private final Context context;

    static Object start(Context c, HandlerThread t, NetworkCapabilities nc, LinkProperties lp)
            throws Exception {
        addWifi(c, nc);
        AgentR a = new AgentR(c, t, nc, lp, config());
        a.register();
        a.markConnected();
        return a;
    }

    AgentR(Context c, HandlerThread t, NetworkCapabilities nc, LinkProperties lp,
            NetworkAgentConfig config) {
        super(c, t.getLooper(), NetApp.TAG, nc, lp, NetApp.SCORE, config, null);
        context = c;
    }

    /** Takes the network away (NetApp calls it by its name). */
    void stop() {
        unregister();
    }

    /** Metered or not (NetApp calls it by its name). */
    void capabilities(NetworkCapabilities nc) {
        addWifi(context, nc);
        sendNetworkCapabilities(nc);
    }

    /**
     * What a Wi-Fi network says about itself. Android's own screens ask for
     * it: without it the Internet tile said "Networks unavailable". Android 15
     * also looks the network up among the saved ones, so it is one of them.
     * Android 11 keeps no such details with a network.
     */
    private static void addWifi(Context c, NetworkCapabilities nc) {
        if (Build.VERSION.SDK_INT < 31) return;
        try {
            if (saved < 0) saved = save(c);
            WifiInfo info = new WifiInfo.Builder()
                    .setSsid(SSID.getBytes("UTF-8"))
                    .setRssi(-45)
                    .setNetworkId(saved)
                    .build();
            NetApp.call(info, "setIsPrimary", new Class<?>[] {boolean.class}, true);
            NetApp.call(nc, "setTransportInfo", new Class<?>[] {TransportInfo.class}, info);
        } catch (Exception e) {
            // A network without a name is still a network.
            Log.w(NetApp.TAG, "no Wi-Fi details for the network", e);
        }
    }

    /** -1 until the system has read its saved networks, at the end of the boot. */
    @SuppressWarnings("deprecation")
    private static int save(Context c) {
        WifiConfiguration w = new WifiConfiguration();
        w.SSID = '"' + SSID + '"';
        w.allowedKeyManagement.set(WifiConfiguration.KeyMgmt.NONE);
        return c.getSystemService(WifiManager.class).addNetwork(w);
    }

    @Override
    protected void unwanted() {
        // Not called on Android 11 and later.
    }

    @Override
    public void onNetworkUnwanted() {
        // The only network: stays.
        Log.w(NetApp.TAG, "network reported unwanted; keeping it");
    }

    /**
     * Wi-Fi as the network's legacy type, which apps read from
     * getActiveNetworkInfo(). The setters are hidden on Android 11.
     */
    private static NetworkAgentConfig config() throws Exception {
        Class<?> builder = Class.forName("android.net.NetworkAgentConfig$Builder");
        Object b = builder.getConstructor().newInstance();
        try {
            NetApp.call(b, "setLegacyType", new Class<?>[] {int.class}, NetApp.TYPE_WIFI);
            NetApp.call(b, "setLegacyTypeName", new Class<?>[] {String.class}, "WIFI");
        } catch (Exception e) {
            // A network without the legacy type is still a network.
            Log.w(NetApp.TAG, "no legacy type for the network", e);
        }
        return (NetworkAgentConfig) NetApp.call(b, "build", new Class<?>[0]);
    }
}
