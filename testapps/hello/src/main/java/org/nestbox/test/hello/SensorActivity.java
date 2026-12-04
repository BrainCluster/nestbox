package org.nestbox.test.hello;

import android.app.Activity;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.SystemClock;
import android.util.Log;
import android.widget.TextView;

/**
 * Listens to the accelerometer, gyroscope and magnetic field sensor for a
 * few seconds ("seconds" extra, default 3) at SENSOR_DELAY_GAME, for the
 * sensor test (card D5), and logs one line per sensor (tag NestboxSensor):
 *
 * <pre>result: TYPE N events, R Hz, mean X Y Z, magnitude M, age A ms, range G</pre>
 *
 * or "result: TYPE none" for a sensor the guest does not list, then
 * "result: done". Age is how old the last reading was when it arrived (its
 * timestamp against elapsedRealtimeNanos); range is the sensor's
 * maximum range.
 */
public class SensorActivity extends Activity implements SensorEventListener {
    private static final String TAG = "NestboxSensor";
    private static final int[] TYPES = {
        Sensor.TYPE_ACCELEROMETER, Sensor.TYPE_GYROSCOPE, Sensor.TYPE_MAGNETIC_FIELD,
    };
    private static final String[] NAMES = {"accelerometer", "gyroscope", "magnetic"};

    private SensorManager manager;
    private final Sensor[] sensors = new Sensor[3];
    private final int[] count = new int[3];
    private final double[][] sum = new double[3][3];
    private final long[] age = new long[3];
    private long start;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        TextView text = new TextView(this);
        text.setText("Reading sensors");
        text.setTextSize(24);
        setContentView(text);
        manager = (SensorManager) getSystemService(SENSOR_SERVICE);
        start = SystemClock.elapsedRealtime();
        for (int i = 0; i < TYPES.length; i++) {
            sensors[i] = manager.getDefaultSensor(TYPES[i]);
            if (sensors[i] != null) {
                manager.registerListener(this, sensors[i], SensorManager.SENSOR_DELAY_GAME);
            }
        }
        int seconds = getIntent().getIntExtra("seconds", 3);
        new Handler(getMainLooper()).postDelayed(new Runnable() {
            @Override
            public void run() {
                report();
                finish();
            }
        }, seconds * 1000L);
    }

    @Override
    public void onSensorChanged(SensorEvent e) {
        for (int i = 0; i < TYPES.length; i++) {
            if (e.sensor.getType() != TYPES[i]) continue;
            count[i]++;
            for (int k = 0; k < 3; k++) sum[i][k] += e.values[k];
            age[i] = (SystemClock.elapsedRealtimeNanos() - e.timestamp) / 1000000;
        }
    }

    @Override
    public void onAccuracyChanged(Sensor sensor, int accuracy) {}

    private void report() {
        manager.unregisterListener(this);
        double secs = (SystemClock.elapsedRealtime() - start) / 1000.0;
        for (int i = 0; i < TYPES.length; i++) {
            if (sensors[i] == null) {
                Log.i(TAG, "result: " + NAMES[i] + " none");
                continue;
            }
            int n = Math.max(count[i], 1);
            double x = sum[i][0] / n, y = sum[i][1] / n, z = sum[i][2] / n;
            Log.i(TAG, String.format(java.util.Locale.ROOT,
                    "result: %s %d events, %.0f Hz, mean %.2f %.2f %.2f, magnitude %.2f, age %d ms, range %.1f",
                    NAMES[i], count[i], count[i] / secs, x, y, z, Math.sqrt(x * x + y * y + z * z), age[i],
                    sensors[i].getMaximumRange()));
        }
        Log.i(TAG, "result: done");
    }

    @Override
    protected void onDestroy() {
        manager.unregisterListener(this);
        super.onDestroy();
    }
}
