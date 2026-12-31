package org.nestbox.test.misbehave;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.view.SurfaceHolder;
import android.view.SurfaceView;

/**
 * A surface drawn by software, all of it green once and then only a part of
 * it, again and again: a red square around the middle, half as wide as the
 * surface. {@code part16} does it with 16-bit pixels. Android 11's graphics
 * mapper sends such a part alone.
 */
class PartBoard extends SurfaceView implements SurfaceHolder.Callback {
    PartBoard(Context c, String mode) {
        super(c);
        getHolder().setFormat(mode.equals("part16") ? PixelFormat.RGB_565 : PixelFormat.RGBA_8888);
        getHolder().addCallback(this);
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int w, int h) {
        Canvas all = holder.lockCanvas();
        all.drawColor(Color.GREEN);
        holder.unlockCanvasAndPost(all);
        for (int i = 0; i < 4; i++) {
            Canvas part = holder.lockCanvas(new Rect(w / 4, h / 2 - w / 4, w * 3 / 4, h / 2 + w / 4));
            part.drawColor(Color.RED);
            holder.unlockCanvasAndPost(part);
        }
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
    }
}
