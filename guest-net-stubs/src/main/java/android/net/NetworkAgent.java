package android.net;

import android.content.Context;
import android.os.Handler;
import android.os.Looper;

/**
 * Compile-time stand-in for the hidden framework class of Android 7.1
 * (frameworks/base/core/java/android/net/NetworkAgent.java). Only the
 * members NestboxNet uses, with the guest's signatures.
 */
public abstract class NetworkAgent extends Handler {
    public NetworkAgent(Looper looper, Context context, String logTag, NetworkInfo ni,
            NetworkCapabilities nc, LinkProperties lp, int score) {
        throw new RuntimeException("stub");
    }

    public void sendNetworkInfo(NetworkInfo networkInfo) {
        throw new RuntimeException("stub");
    }

    public void sendLinkProperties(LinkProperties linkProperties) {
        throw new RuntimeException("stub");
    }

    public void sendNetworkCapabilities(NetworkCapabilities networkCapabilities) {
        throw new RuntimeException("stub");
    }

    protected abstract void unwanted();

    // Android 11 and later (system API there): the agent registers with
    // register() and reports itself connected with markConnected().
    public NetworkAgent(Context context, Looper looper, String logTag,
            NetworkCapabilities nc, LinkProperties lp, int score, NetworkAgentConfig config,
            NetworkProvider provider) {
        throw new RuntimeException("stub");
    }

    public Network register() {
        throw new RuntimeException("stub");
    }

    public void markConnected() {
        throw new RuntimeException("stub");
    }

    public void unregister() {
        throw new RuntimeException("stub");
    }

    public void onNetworkUnwanted() {
        throw new RuntimeException("stub");
    }
}
