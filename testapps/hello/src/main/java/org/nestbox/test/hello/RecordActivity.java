package org.nestbox.test.hello;

import android.app.Activity;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;
import android.os.Bundle;
import android.os.SystemClock;
import android.util.Log;
import android.widget.TextView;

/**
 * Records from the microphone for a few seconds ("seconds" extra, default
 * 3; "rate", default 48000; "channels", 1 or 2), for audio tests (card R6),
 * and logs what it heard (tag NestboxRecord): its level, pitch from zero
 * crossings, and how long the recording took. Needs RECORD_AUDIO, which a
 * test grants with pm grant.
 */
public class RecordActivity extends Activity {
    private static final String TAG = "NestboxRecord";
    private volatile boolean stop;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        TextView text = new TextView(this);
        text.setText("Recording");
        text.setTextSize(24);
        setContentView(text);
        final int seconds = getIntent().getIntExtra("seconds", 3);
        final int rate = getIntent().getIntExtra("rate", 48000);
        final int channels = getIntent().getIntExtra("channels", 1);
        new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    record(seconds, rate, channels);
                } catch (Exception e) {
                    Log.e(TAG, "result: failed " + e);
                }
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        finish();
                    }
                });
            }
        }, "record").start();
    }

    @Override
    protected void onDestroy() {
        stop = true;
        super.onDestroy();
    }

    private void record(int seconds, int rate, int channels) {
        int mask = channels == 2 ? AudioFormat.CHANNEL_IN_STEREO : AudioFormat.CHANNEL_IN_MONO;
        int min = AudioRecord.getMinBufferSize(rate, mask, AudioFormat.ENCODING_PCM_16BIT);
        AudioRecord rec = new AudioRecord(MediaRecorder.AudioSource.MIC, rate, mask,
                AudioFormat.ENCODING_PCM_16BIT, Math.max(min, rate * channels * 2 / 5));
        if (rec.getState() != AudioRecord.STATE_INITIALIZED) {
            Log.e(TAG, "result: failed to open " + rate + " Hz " + channels + " ch");
            rec.release();
            return;
        }
        short[] buf = new short[rate / 10 * channels];
        long frames = 0, want = (long) seconds * rate;
        int peak = 0, crossings = 0;
        short last = 0;
        long t0 = SystemClock.elapsedRealtime();
        rec.startRecording();
        while (frames < want && !stop) {
            int n = rec.read(buf, 0, buf.length);
            if (n <= 0) {
                Log.e(TAG, "result: read " + n);
                break;
            }
            // The first channel of each frame; the first 0.3 s may be the
            // microphone settling and are not counted.
            for (int i = 0; i + channels <= n; i += channels, frames++) {
                if (frames < rate * 3 / 10) continue;
                short v = buf[i];
                peak = Math.max(peak, Math.abs((int) v));
                if ((v >= 0) != (last >= 0)) crossings++;
                last = v;
            }
        }
        long ms = SystemClock.elapsedRealtime() - t0;
        rec.stop();
        rec.release();
        long counted = Math.max(1, frames - rate * 3 / 10);
        long hz = (long) crossings / 2 * rate / counted;
        Log.i(TAG, "result: " + frames + " frames at " + rate + " Hz, " + channels + " ch, in " + ms
                + " ms, peak " + peak + ", about " + hz + " Hz");
    }
}
