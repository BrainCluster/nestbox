package org.nestbox.test.hello;

import android.app.Activity;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.os.Bundle;
import android.widget.TextView;

/**
 * Plays a 440 Hz sine for a few seconds ("seconds" extra, default 3), for
 * audio tests: the host can check the pitch and level that arrive. With
 * "focus" (an AudioManager.AUDIOFOCUS_GAIN value) it takes the audio focus
 * meanwhile, as the phone's other app in focus tests.
 */
public class ToneActivity extends Activity {
    private static final AudioManager.OnAudioFocusChangeListener FOCUS =
            new AudioManager.OnAudioFocusChangeListener() {
                @Override
                public void onAudioFocusChange(int change) {
                }
            };

    private volatile boolean stop;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        TextView text = new TextView(this);
        text.setText("Playing 440 Hz");
        text.setTextSize(24);
        setContentView(text);
        final int seconds = getIntent().getIntExtra("seconds", 3);
        final int focus = getIntent().getIntExtra("focus", 0);
        new Thread(new Runnable() {
            @Override
            public void run() {
                AudioManager audio = (AudioManager) getSystemService(AUDIO_SERVICE);
                if (focus != 0) {
                    audio.requestAudioFocus(FOCUS, AudioManager.STREAM_MUSIC, focus);
                }
                play(seconds);
                if (focus != 0) {
                    audio.abandonAudioFocus(FOCUS);
                }
            }
        }, "tone").start();
    }

    @Override
    protected void onDestroy() {
        stop = true;
        super.onDestroy();
    }

    private void play(int seconds) {
        final int rate = 44100;
        int min = AudioTrack.getMinBufferSize(rate, AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT);
        AudioTrack track = new AudioTrack(AudioManager.STREAM_MUSIC, rate,
                AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT,
                Math.max(min, rate / 5), AudioTrack.MODE_STREAM);
        short[] chunk = new short[rate / 10];
        long sample = 0;
        track.play();
        for (int i = 0; i < seconds * 10 && !stop; i++) {
            for (int j = 0; j < chunk.length; j++, sample++) {
                chunk[j] = (short) (12000 * Math.sin(2 * Math.PI * 440 * sample / rate));
            }
            track.write(chunk, 0, chunk.length);
        }
        track.stop();
        track.release();
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                finish();
            }
        });
    }
}
