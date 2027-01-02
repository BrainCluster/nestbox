package org.nestbox.guest.net;

import android.app.Application;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.NetworkAgent;
import android.net.NetworkCapabilities;
import android.net.NetworkInfo;
import android.os.Build;
import android.os.FileObserver;
import android.os.Handler;
import android.os.HandlerThread;
import android.util.Log;

import java.io.BufferedReader;
import java.io.FileReader;
import java.io.IOException;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.net.InetAddress;

/**
 * Tells the guest's ConnectivityService that there is one network, connected
 * while the phone has one (card W3, docs/specs/network.md).
 *
 * Guest sockets are the host app's sockets, so traffic goes wherever the
 * phone's own default network goes; name lookups are answered by the
 * supervisor. What is missing without this class is the framework's view:
 * no default network, so apps believe they are offline.
 *
 * The network is presented as Wi-Fi on "eth0". Its addresses are
 * placeholders in the emulator's range; nothing routes by them.
 *
 * Whether the phone is online, and on which network, the host app writes to
 * STATE (network.md section 11). When the phone changes its network, this one
 * ends and a new one begins, as on a phone: apps' connections are broken
 * then, and that is how they hear of it.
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
    static final int TYPE_WIFI = 1;       // ConnectivityManager.TYPE_WIFI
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
    static final int SCORE = 70;

    private static final String STATE_DIR = "/sys/class/net/" + IFACE;
    private static final String STATE = "nestbox";

    /** The registered network's agent; null: offline. */
    private Object agent;
    private HandlerThread thread;
    /** What the agent was made from: the phone's network and whether it is metered. */
    private String network = "0";
    private boolean metered;
    private FileObserver watch;

    @Override
    public void onCreate() {
        super.onCreate();
        try {
            thread = new HandlerThread("NestboxNet");
            thread.start();
            // The host app writes a new file and renames it into place.
            final Handler handler = new Handler(thread.getLooper());
            final Runnable follow = new Runnable() {
                @Override
                public void run() {
                    follow();
                }
            };
            watch = new FileObserver(STATE_DIR, FileObserver.MOVED_TO | FileObserver.CLOSE_WRITE) {
                @Override
                public void onEvent(int event, String name) {
                    if (STATE.equals(name)) handler.post(follow);
                }
            };
            watch.startWatching();
            follow();
        } catch (Exception e) {
            Log.e(TAG, "cannot follow the phone's network", e);
        }
        // Older versions have no FUSE storage by MediaProvider: apps announce
        // their files themselves, on a phone as well.
        if (Build.VERSION.SDK_INT >= 30) {
            if (Build.VERSION.SDK_INT >= 31) named();
            try {
                newer("MediaWatch").getDeclaredMethod("start", Context.class).invoke(null, this);
            } catch (Exception e) {
                Log.e(TAG, "cannot watch shared storage", e);
            }
        }
    }

    /** Tells the network's Wi-Fi details again once they can be complete (AgentR.addWifi). */
    private void named() {
        registerReceiver(new BroadcastReceiver() {
            @Override
            public void onReceive(Context context, Intent intent) {
                synchronized (NetApp.this) {
                    try {
                        if (agent != null) sendCapabilities();
                    } catch (Exception e) {
                        Log.e(TAG, "cannot name the network", e);
                    }
                }
            }
        }, new IntentFilter(Intent.ACTION_BOOT_COMPLETED), null, new Handler(thread.getLooper()));
    }

    /**
     * A class for Android 11 and later, by its name: older ROMs are built
     * without them (Android.mk), as their framework lacks what they use.
     */
    private static Class<?> newer(String name) throws Exception {
        return Class.forName("org.nestbox.guest.net." + name);
    }

    /** Makes the guest's network what STATE says; online without the file (an older host app). */
    private synchronized void follow() {
        String net = "1";
        boolean paid = false;
        try (BufferedReader r = new BufferedReader(new FileReader(STATE_DIR + "/" + STATE))) {
            String line = r.readLine();
            String[] words = line == null ? new String[0] : line.trim().split(" ");
            if (words.length >= 2) {
                net = words[0];
                paid = words[1].equals("1");
            }
        } catch (IOException e) {
            Log.i(TAG, "no " + STATE + ": always online");
        }
        try {
            boolean same = net.equals(network);
            if (same && paid == metered) return;
            metered = paid;
            network = net;
            if (same) {
                if (agent != null) sendCapabilities();
                return;
            }
            if (agent != null) stop();
            if (!net.equals("0")) start(this);
        } catch (Exception e) {
            Log.e(TAG, "cannot change the network", e);
        }
    }

    private void stop() throws Exception {
        Object a = agent;
        agent = null;
        if (Build.VERSION.SDK_INT >= 30) {
            a.getClass().getDeclaredMethod("stop").invoke(a);
        } else {
            NetworkInfo info = ((Agent) a).info;
            call(info, "setIsAvailable", new Class<?>[] {boolean.class}, false);
            detailed(info, NetworkInfo.DetailedState.DISCONNECTED);
            ((Agent) a).sendNetworkInfo(info);
        }
        Log.i(TAG, "network gone");
    }

    private void sendCapabilities() throws Exception {
        if (Build.VERSION.SDK_INT >= 30) {
            agent.getClass().getDeclaredMethod("capabilities", NetworkCapabilities.class)
                    .invoke(agent, capabilities());
        } else {
            ((Agent) agent).sendNetworkCapabilities(capabilities());
        }
        Log.i(TAG, "network " + (metered ? "metered" : "not metered"));
    }

    private static void detailed(NetworkInfo info, NetworkInfo.DetailedState state)
            throws Exception {
        call(info, "setDetailedState",
                new Class<?>[] {NetworkInfo.DetailedState.class, String.class, String.class},
                state, null, null);
    }

    private void start(Context context) throws Exception {
        if (Build.VERSION.SDK_INT >= 30) {
            // Android 12 removed the constructor below; 11 already has this
            // one. Registering needs NETWORK_FACTORY from 11 on: the host
            // app gives these guests a build signed with the platform key
            // (network.md section 6).
            agent = newer("AgentR").getDeclaredMethod("start", Context.class, HandlerThread.class,
                    NetworkCapabilities.class, LinkProperties.class)
                    .invoke(null, context, thread, capabilities(), linkProperties());
            Log.i(TAG, "network registered on " + IFACE);
            return;
        }

        NetworkInfo info = newInfo();
        Agent a = new Agent(thread, context, info, capabilities(), linkProperties());
        agent = a;
        // Registration happens in the constructor; the network becomes
        // usable when the agent reports it connected.
        detailed(info, NetworkInfo.DetailedState.CONNECTED);
        a.sendNetworkInfo(info);
        Log.i(TAG, "network registered on " + IFACE);
    }

    static final class Agent extends NetworkAgent {
        final NetworkInfo info;

        Agent(HandlerThread t, Context c, NetworkInfo ni, NetworkCapabilities nc, LinkProperties lp) {
            super(t.getLooper(), c, TAG, ni, nc, lp, SCORE);
            info = ni;
        }

        @Override
        protected void unwanted() {
            // The only network: stays. Also comes after it ended.
            Log.w(TAG, "network reported unwanted");
        }
    }

    private static NetworkInfo newInfo() throws Exception {
        Constructor<NetworkInfo> c = NetworkInfo.class.getConstructor(
                int.class, int.class, String.class, String.class);
        NetworkInfo info = c.newInstance(TYPE_WIFI, 0, "WIFI", "");
        call(info, "setIsAvailable", new Class<?>[] {boolean.class}, true);
        detailed(info, NetworkInfo.DetailedState.CONNECTING);
        return info;
    }

    private NetworkCapabilities capabilities() throws Exception {
        NetworkCapabilities nc = NetworkCapabilities.class.getConstructor().newInstance();
        call(nc, "addTransportType", new Class<?>[] {int.class}, TRANSPORT_WIFI);
        for (int cap : new int[] {CAP_INTERNET, CAP_NOT_RESTRICTED, CAP_TRUSTED, CAP_NOT_VPN}) {
            call(nc, "addCapability", new Class<?>[] {int.class}, cap);
        }
        if (!metered) {
            call(nc, "addCapability", new Class<?>[] {int.class}, CAP_NOT_METERED);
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

    static Object call(Object target, String name, Class<?>[] types, Object... args)
            throws Exception {
        Method m = target.getClass().getMethod(name, types);
        return m.invoke(target, args);
    }
}
