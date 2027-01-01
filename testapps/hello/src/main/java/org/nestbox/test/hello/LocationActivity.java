package org.nestbox.test.hello;

import android.app.Activity;
import android.location.Address;
import android.location.Criteria;
import android.location.Geocoder;
import android.location.GnssStatus;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.util.Log;
import android.widget.TextView;

import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.TreeMap;

/**
 * What an app that wants a position finds (docs/specs/gps.md): listens to
 * every location provider and the satellites for a few seconds ("seconds"
 * extra, default 10), asks for an address, and logs (tag NestboxLocation):
 *
 * <pre>
 * result: provider NAME enabled=B fixes=N first=S s last=LAT,LNG alt=A acc=M speed=V bearing=D
 * result: best fine=NAME coarse=NAME
 * result: satellites N, U used in the fix
 * result: geocoder present=B address=TEXT
 * result: done
 * </pre>
 */
public class LocationActivity extends Activity {
    private static final String TAG = "NestboxLocation";

    private static class Seen {
        int fixes;
        long first;
        Location last;
    }

    private LocationManager manager;
    private final Map<String, Seen> seen = new TreeMap<>();
    private final Map<String, LocationListener> listeners = new TreeMap<>();
    private GnssStatus.Callback callback;
    private int satellites = -1;
    private int used;
    private long start;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        TextView text = new TextView(this);
        text.setText("Reading the location");
        text.setTextSize(24);
        setContentView(text);
        manager = (LocationManager) getSystemService(LOCATION_SERVICE);
        start = System.currentTimeMillis();
        try {
            for (String p : manager.getAllProviders()) listen(p);
            if (Build.VERSION.SDK_INT >= 24) satellites();
        } catch (SecurityException e) {
            Log.i(TAG, "result: no permission: " + e.getMessage());
        }
        int seconds = getIntent().getIntExtra("seconds", 10);
        new Handler(getMainLooper()).postDelayed(new Runnable() {
            @Override
            public void run() {
                report();
            }
        }, seconds * 1000L);
    }

    private void listen(String provider) {
        final Seen s = new Seen();
        LocationListener l = new LocationListener() {
            @Override
            public void onLocationChanged(Location location) {
                if (s.fixes++ == 0) s.first = System.currentTimeMillis() - start;
                s.last = location;
            }

            @Override
            public void onStatusChanged(String p, int status, Bundle extras) {}

            @Override
            public void onProviderEnabled(String p) {}

            @Override
            public void onProviderDisabled(String p) {}
        };
        seen.put(provider, s);
        listeners.put(provider, l);
        manager.requestLocationUpdates(provider, 0, 0, l);
    }

    private void satellites() {
        callback = new GnssStatus.Callback() {
            @Override
            public void onSatelliteStatusChanged(GnssStatus status) {
                satellites = status.getSatelliteCount();
                used = 0;
                for (int i = 0; i < satellites; i++) {
                    if (status.usedInFix(i)) used++;
                }
            }
        };
        manager.registerGnssStatusCallback(callback);
    }

    private void stop() {
        for (LocationListener l : listeners.values()) manager.removeUpdates(l);
        listeners.clear();
        if (callback != null) manager.unregisterGnssStatusCallback(callback);
        callback = null;
    }

    private String best(int accuracy) {
        Criteria c = new Criteria();
        c.setAccuracy(accuracy);
        return manager.getBestProvider(c, true);
    }

    private void report() {
        stop();
        Location any = null;
        for (Map.Entry<String, Seen> e : seen.entrySet()) {
            Seen s = e.getValue();
            String line = "result: provider " + e.getKey() + " enabled=" + manager.isProviderEnabled(e.getKey())
                    + " fixes=" + s.fixes;
            if (s.last != null) {
                any = s.last;
                line += String.format(Locale.ROOT,
                        " first=%.1f s last=%.5f,%.5f alt=%.1f acc=%.1f speed=%.1f bearing=%.1f",
                        s.first / 1000.0, any.getLatitude(), any.getLongitude(), any.getAltitude(),
                        any.getAccuracy(), any.getSpeed(), any.getBearing());
            }
            Log.i(TAG, line);
        }
        Log.i(TAG, "result: best fine=" + best(Criteria.ACCURACY_FINE) + " coarse=" + best(Criteria.ACCURACY_COARSE));
        Log.i(TAG, "result: satellites " + satellites + ", " + used + " used in the fix");
        final Location at = any;
        new Thread() {
            @Override
            public void run() {
                String address = "no position";
                if (at != null) {
                    try {
                        List<Address> found = new Geocoder(LocationActivity.this)
                                .getFromLocation(at.getLatitude(), at.getLongitude(), 1);
                        address = found == null || found.isEmpty() ? "none" : String.valueOf(found.get(0).getAddressLine(0));
                    } catch (Exception e) {
                        address = e.toString();
                    }
                }
                Log.i(TAG, "result: geocoder present=" + Geocoder.isPresent() + " address=" + address);
                Log.i(TAG, "result: done");
                finish();
            }
        }.start();
    }

    @Override
    protected void onDestroy() {
        stop();
        super.onDestroy();
    }
}
