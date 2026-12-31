package org.nestbox.test.misbehave;

import android.app.Activity;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.os.Bundle;
import android.os.Handler;
import android.os.Process;
import android.view.MotionEvent;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;

import java.io.BufferedReader;
import java.io.FileReader;
import java.io.IOException;

/**
 * Does one thing wrong, picked by the file /data/local/tmp/misbehave: good,
 * crash, native (a fatal signal), exit, hang (on the first touch), black or
 * leak (a child process that outlives it). Or it does something unusual that
 * is allowed and must look right: see {@link GlBoard} and {@link PartBoard}.
 */
public class MisbehaveActivity extends Activity {
    private String mode = "good";

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        try (BufferedReader r = new BufferedReader(new FileReader("/data/local/tmp/misbehave"))) {
            mode = r.readLine().trim();
        } catch (IOException e) {
            // Not there: good.
        }
        requestWindowFeature(Window.FEATURE_NO_TITLE);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);
        setContentView(mode.equals("black") ? blank()
                : mode.startsWith("gl") ? new GlBoard(this, mode)
                : mode.startsWith("part") ? new PartBoard(this, mode) : new Board(this));
        new Handler().postDelayed(new Runnable() {
            @Override
            public void run() {
                later();
            }
        }, 3000);
    }

    private View blank() {
        View v = new View(this);
        v.setBackgroundColor(Color.BLACK);
        return v;
    }

    private void later() {
        if (mode.equals("crash")) throw new IllegalStateException("misbehaving on purpose");
        if (mode.equals("native")) Process.sendSignal(Process.myPid(), 11);
        if (mode.equals("exit")) System.exit(0);
        if (mode.equals("leak")) {
            try {
                Runtime.getRuntime().exec(new String[] {"/system/bin/sh", "-c", "sleep 600 & sleep 600"});
            } catch (IOException e) {
                throw new RuntimeException(e);
            }
        }
    }

    /** Coloured squares that change all the time and with touches. */
    private class Board extends View {
        private final Paint paint = new Paint();
        private int frame;

        Board(Context c) {
            super(c);
        }

        @Override
        protected void onDraw(Canvas c) {
            int n = 8, w = getWidth() / n + 1, h = getHeight() / n + 1;
            for (int i = 0; i < n * n; i++) {
                paint.setColor(Color.HSVToColor(new float[] {(i * 23 + frame) % 360, 0.8f, 0.9f}));
                c.drawRect((i % n) * w, (i / n) * h, (i % n + 1) * w, (i / n + 1) * h, paint);
            }
            frame += 3;
            invalidate();
        }

        @Override
        public boolean onTouchEvent(MotionEvent e) {
            if (mode.equals("hang")) {
                while (true) {
                    // Never returns: "not responding".
                }
            }
            frame += 40;
            return true;
        }
    }
}
