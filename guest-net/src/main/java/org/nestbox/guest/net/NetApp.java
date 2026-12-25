package org.nestbox.guest.net;

import android.app.Application;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.NetworkAgent;
import android.net.NetworkCapabilities;
import android.net.NetworkAgentConfig;
import android.net.NetworkInfo;
import android.os.Build;
import android.os.HandlerThread;
import android.util.Log;

import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.net.InetAddress;

/**
 * Tells the guest's ConnectivityService that there is one network, always
 * connected (card W3, docs/specs/network.md).
 *
 * Guest sockets are the host app's sockets, so traffic goes wherever the
 * phone's own default network goes; name lookups are answered by the
 * supervisor. What is missing without this class is the framework's view:
 * no default network, so apps believe they are offline.
 *
 * The network is presented as Wi-Fi on "eth0". Its addresses are
 * placeholders in the emulator's range; nothing routes by them.
 *
 * Most of the API used here is hidden in the SDK and reached by
 * reflection; NetworkAgent itself comes from a compile-time stub.
 */
public class NetApp extends Application {
    static final String TAG = "NestboxNet";

    private static final String IFACE = "eth0";
    // Wi-Fi, not Ethernet: apps and their libraries often look for Wi-Fi or
    // mobile data and treat anything else as offline (an ad library in Cut
    // the Rope: "WiFi Connectivity not available"). network.md section 6.
    private static final int TYPE_WIFI = 1;       // ConnectivityManager.TYPE_WIFI
    private static final int TRANSPORT_WIFI = 1;  // NetworkCapabilities
    private static final int CAP_NOT_METERED = 11;
    private static final int CAP_INTERNET = 12;
    private static final int CAP_NOT_RESTRICTED = 13;
    private static final int CAP_TRUSTED = 14;
    private static final int CAP_NOT_VPN = 15;
    /**
     * Android 12 and later: the framework's default requests ask for it, and
     * a network that satisfies no request is torn down after 5 s.
     */
    private static final int CAP_NOT_VCN_MANAGED = 28;
    /** The score of a wired Ethernet network (EthernetNetworkFactory). */
    private static final int SCORE = 70;

    private Object agent;

    @Override
    public void onCreate() {
        super.onCreate();
        try {
            start(this);
        } catch (Exception e) {
            Log.e(TAG, "cannot register the network", e);
        }
        // Older versions have no FUSE storage by MediaProvider: apps announce
        // their files themselves, on a phone as well.
        if (Build.VERSION.SDK_INT >= 30) MediaWatch.start(this);
    }

    private void start(Context context) throws Exception {
        HandlerThread thread = new HandlerThread("NestboxNet");
        thread.start();

        if (Build.VERSION.SDK_INT >= 30) {
            // Android 12 removed the constructor below; 11 already has this
            // one. Registering needs NETWORK_FACTORY from 11 on: the host
            // app gives these guests a build signed with the platform key
            // (network.md section 6).
            AgentR a = new AgentR(context, thread, capabilities(), linkProperties(), configR());
            agent = a;
            a.register();
            a.markConnected();
            Log.i(TAG, "network registered on " + IFACE);
            return;
        }

        NetworkInfo info = newInfo();
        Agent a = new Agent(thread, context, info, capabilities(), linkProperties());
        agent = a;
        // Registration happens in the constructor; the network becomes
        // usable when the agent reports it connected.
        call(info, "setDetailedState",
                new Class<?>[] {NetworkInfo.DetailedState.class, String.class, String.class},
                NetworkInfo.DetailedState.CONNECTED, null, null);
        a.sendNetworkInfo(info);
        Log.i(TAG, "network registered on " + IFACE);
    }

    static final class Agent extends NetworkAgent {
        Agent(HandlerThread t, Context c, NetworkInfo ni, NetworkCapabilities nc, LinkProperties lp) {
            super(t.getLooper(), c, TAG, ni, nc, lp, SCORE);
        }

        @Override
        protected void unwanted() {
            // The only network: stays.
            Log.w(TAG, "network reported unwanted; keeping it");
        }
    }

    /** The agent of Android 11 and later. */
    static final class AgentR extends NetworkAgent {
        AgentR(Context c, HandlerThread t, NetworkCapabilities nc, LinkProperties lp,
                NetworkAgentConfig config) {
            super(c, t.getLooper(), TAG, nc, lp, SCORE, config, null);
        }

        @Override
        protected void unwanted() {
            // Not called on Android 11 and later.
        }

        @Override
        public void onNetworkUnwanted() {
            // The only network: stays.
            Log.w(TAG, "network reported unwanted; keeping it");
        }
    }

    /**
     * Wi-Fi as the network's legacy type, which apps read from
     * getActiveNetworkInfo(). The setters are hidden on Android 11.
     */
    private static NetworkAgentConfig configR() throws Exception {
        Class<?> builder = Class.forName("android.net.NetworkAgentConfig$Builder");
        Object b = builder.getConstructor().newInstance();
        try {
            call(b, "setLegacyType", new Class<?>[] {int.class}, TYPE_WIFI);
            call(b, "setLegacyTypeName", new Class<?>[] {String.class}, "WIFI");
        } catch (Exception e) {
            // A network without the legacy type is still a network.
            Log.w(TAG, "no legacy type for the network", e);
        }
        return (NetworkAgentConfig) call(b, "build", new Class<?>[0]);
    }

    private static NetworkInfo newInfo() throws Exception {
        Constructor<NetworkInfo> c = NetworkInfo.class.getConstructor(
                int.class, int.class, String.class, String.class);
        NetworkInfo info = c.newInstance(TYPE_WIFI, 0, "WIFI", "");
        call(info, "setIsAvailable", new Class<?>[] {boolean.class}, true);
        call(info, "setDetailedState",
                new Class<?>[] {NetworkInfo.DetailedState.class, String.class, String.class},
                NetworkInfo.DetailedState.CONNECTING, null, null);
        return info;
    }

    private static NetworkCapabilities capabilities() throws Exception {
        NetworkCapabilities nc = NetworkCapabilities.class.getConstructor().newInstance();
        call(nc, "addTransportType", new Class<?>[] {int.class}, TRANSPORT_WIFI);
        for (int cap : new int[] {CAP_INTERNET, CAP_NOT_RESTRICTED, CAP_TRUSTED, CAP_NOT_VPN,
                CAP_NOT_METERED}) {
            call(nc, "addCapability", new Class<?>[] {int.class}, cap);
        }
        if (Build.VERSION.SDK_INT >= 31) {
            call(nc, "addCapability", new Class<?>[] {int.class}, CAP_NOT_VCN_MANAGED);
        }
        call(nc, "setLinkUpstreamBandwidthKbps", new Class<?>[] {int.class}, 100 * 1000);
        call(nc, "setLinkDownstreamBandwidthKbps", new Class<?>[] {int.class}, 100 * 1000);
        return nc;
    }

    private static LinkProperties linkProperties() throws Exception {
        LinkProperties lp = LinkProperties.class.getConstructor().newInstance();
        call(lp, "setInterfaceName", new Class<?>[] {String.class}, IFACE);
        Class<?> linkAddress = Class.forName("android.net.LinkAddress");
        Object addr = linkAddress.getConstructor(String.class).newInstance("10.0.2.15/24");
        call(lp, "addLinkAddress", new Class<?>[] {linkAddress}, addr);
        Class<?> ipPrefix = Class.forName("android.net.IpPrefix");
        Class<?> routeInfo = Class.forName("android.net.RouteInfo");
        Object route = routeInfo.getConstructor(ipPrefix, InetAddress.class, String.class)
                .newInstance(ipPrefix.getConstructor(String.class).newInstance("0.0.0.0/0"),
                        InetAddress.getByName("10.0.2.2"), IFACE);
        call(lp, "addRoute", new Class<?>[] {routeInfo}, route);
        // Never contacted: every lookup goes to dnsproxyd, which the
        // supervisor answers with the phone's resolver. Present because
        // some apps check that a network has DNS servers.
        call(lp, "addDnsServer", new Class<?>[] {InetAddress.class},
                InetAddress.getByName("10.0.2.3"));
        return lp;
    }

    private static Object call(Object target, String name, Class<?>[] types, Object... args)
            throws Exception {
        Method m = target.getClass().getMethod(name, types);
        return m.invoke(target, args);
    }
}
