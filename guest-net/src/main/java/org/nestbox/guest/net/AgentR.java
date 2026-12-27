package org.nestbox.guest.net;

import android.content.Context;
import android.net.LinkProperties;
import android.net.NetworkAgent;
import android.net.NetworkAgentConfig;
import android.net.NetworkCapabilities;
import android.os.HandlerThread;
import android.util.Log;

/** The network agent of Android 11 and later (NetApp starts it by its name). */
final class AgentR extends NetworkAgent {
    static Object start(Context c, HandlerThread t, NetworkCapabilities nc, LinkProperties lp)
            throws Exception {
        AgentR a = new AgentR(c, t, nc, lp, config());
        a.register();
        a.markConnected();
        return a;
    }

    AgentR(Context c, HandlerThread t, NetworkCapabilities nc, LinkProperties lp,
            NetworkAgentConfig config) {
        super(c, t.getLooper(), NetApp.TAG, nc, lp, NetApp.SCORE, config, null);
    }

    /** Takes the network away (NetApp calls it by its name). */
    void stop() {
        unregister();
    }

    /** Metered or not (NetApp calls it by its name). */
    void capabilities(NetworkCapabilities nc) {
        sendNetworkCapabilities(nc);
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
