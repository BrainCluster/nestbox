package org.nestbox.guest.location;

import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.location.Criteria;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.location.LocationProvider;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.WorkSource;
import android.provider.Settings;
import android.util.Log;

import com.android.location.provider.LocationProviderBase;
import com.android.location.provider.ProviderPropertiesUnbundled;
import com.android.location.provider.ProviderRequestUnbundled;

/**
 * The guest's "network" location provider (docs/specs/gps.md). Plain Android
 * has none: an app that asks for it gets an exception, and many do not catch
 * it or wait for its position only. This one gives the GPS's position, which
 * is Nestbox's simulated one or the phone's own; without either it gives
 * none, as a phone without a network.
 */
public class NetworkLocationService extends Service {
    private static final String TAG = "NestboxLocation";

    private Provider provider;

    @Override
    public void onCreate() {
        super.onCreate();
        provider = new Provider(this);
        enableOnce();
        FirstBoot.keepUsbDebuggingOff(this);
    }

    @Override
    public IBinder onBind(Intent intent) {
        return provider.getBinder();
    }

    /**
     * Up to Android 9 each provider has a switch, and a new one is off. It
     * goes on with the GPS the first time; after that it is the user's.
     */
    @SuppressWarnings("deprecation")
    private void enableOnce() {
        if (Build.VERSION.SDK_INT >= 29) return;
        final String done = "nestbox_network_location";
        try {
            if (Settings.Secure.getInt(getContentResolver(), done, 0) != 0) return;
            if (!Settings.Secure.isLocationProviderEnabled(getContentResolver(), LocationManager.GPS_PROVIDER)) return;
            Settings.Secure.setLocationProviderEnabled(
                    getContentResolver(), LocationManager.NETWORK_PROVIDER, true);
            Settings.Secure.putInt(getContentResolver(), done, 1);
        } catch (RuntimeException e) {
            Log.w(TAG, "cannot turn the provider on", e);
        }
    }

    private static class Provider extends LocationProviderBase implements LocationListener {
        private final LocationManager manager;
        private final Handler handler = new Handler(Looper.getMainLooper());

        Provider(Context context) {
            super(TAG, ProviderPropertiesUnbundled.create(
                    false, false, false, false, true, true, true,
                    Criteria.POWER_LOW, Criteria.ACCURACY_FINE));
            manager = (LocationManager) context.getSystemService(Context.LOCATION_SERVICE);
        }

        @Override
        public void onEnable() {}

        @Override
        public void onDisable() {
            listen(false, 0);
        }

        @Override
        public void onSetRequest(ProviderRequestUnbundled request, WorkSource source) {
            listen(request.getReportLocation(), request.getInterval());
        }

        /** The calls come on binder threads, maybe under system_server's locks. */
        private void listen(final boolean on, final long interval) {
            handler.post(new Runnable() {
                @Override
                public void run() {
                    try {
                        manager.removeUpdates(Provider.this);
                        if (on) {
                            manager.requestLocationUpdates(
                                    LocationManager.GPS_PROVIDER, interval, 0, Provider.this, Looper.getMainLooper());
                        }
                    } catch (RuntimeException e) {
                        Log.w(TAG, "no GPS", e);
                    }
                }
            });
        }

        @Override
        public void onLocationChanged(Location location) {
            Location l = new Location(location);
            l.setProvider(LocationManager.NETWORK_PROVIDER);
            l.setExtras(null); // the satellites
            try {
                reportLocation(l);
            } catch (RuntimeException e) {
                Log.w(TAG, "cannot report", e);
            }
        }

        @Override
        public void onStatusChanged(String p, int status, Bundle extras) {}

        @Override
        public void onProviderEnabled(String p) {}

        @Override
        public void onProviderDisabled(String p) {}

        @Override
        public int onGetStatus(Bundle extras) {
            return LocationProvider.AVAILABLE;
        }

        @Override
        public long onGetStatusUpdateTime() {
            return 0;
        }
    }
}
