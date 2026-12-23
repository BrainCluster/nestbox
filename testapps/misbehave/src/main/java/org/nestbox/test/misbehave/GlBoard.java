package org.nestbox.test.misbehave;

import android.content.Context;
import android.graphics.Color;
import android.opengl.GLES11;
import android.opengl.GLES11Ext;
import android.opengl.GLES20;
import android.opengl.GLSurfaceView;
import android.view.MotionEvent;

import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;

/**
 * Coloured squares drawn with GL ES 1 ("gl1...") or 2 ("gl2..."), with
 * something a renderer can trip over: "names" deletes texture names it never
 * made, "fbo" leaves a black framebuffer object of its own bound when the
 * frame ends.
 */
class GlBoard extends GLSurfaceView implements GLSurfaceView.Renderer {
    private static final int SIZE = 64;

    private final boolean gl2, names;
    private volatile int touched;
    private int frame, width, height, fbo;

    GlBoard(Context c, String mode) {
        super(c);
        gl2 = mode.startsWith("gl2");
        names = mode.endsWith("names");
        setEGLContextClientVersion(gl2 ? 2 : 1);
        setRenderer(this);
    }

    @Override
    public void onSurfaceCreated(GL10 gl, EGLConfig config) {
        if (names) return;
        int[] id = new int[1];
        if (gl2) GLES20.glGenTextures(1, id, 0); else GLES11.glGenTextures(1, id, 0);
        int tex = id[0];
        if (gl2) {
            GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, tex);
            GLES20.glTexImage2D(GLES20.GL_TEXTURE_2D, 0, GLES20.GL_RGBA, SIZE, SIZE, 0,
                    GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, null);
            GLES20.glGenFramebuffers(1, id, 0);
            GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, id[0]);
            GLES20.glFramebufferTexture2D(GLES20.GL_FRAMEBUFFER, GLES20.GL_COLOR_ATTACHMENT0,
                    GLES20.GL_TEXTURE_2D, tex, 0);
        } else {
            GLES11.glBindTexture(GLES11.GL_TEXTURE_2D, tex);
            GLES11.glTexImage2D(GLES11.GL_TEXTURE_2D, 0, GLES11.GL_RGBA, SIZE, SIZE, 0,
                    GLES11.GL_RGBA, GLES11.GL_UNSIGNED_BYTE, null);
            GLES11Ext.glGenFramebuffersOES(1, id, 0);
            GLES11Ext.glBindFramebufferOES(GLES11Ext.GL_FRAMEBUFFER_OES, id[0]);
            GLES11Ext.glFramebufferTexture2DOES(GLES11Ext.GL_FRAMEBUFFER_OES,
                    GLES11Ext.GL_COLOR_ATTACHMENT0_OES, GLES11.GL_TEXTURE_2D, tex, 0);
        }
        fbo = id[0];
    }

    @Override
    public void onSurfaceChanged(GL10 gl, int w, int h) {
        width = w;
        height = h;
    }

    @Override
    public void onDrawFrame(GL10 gl) {
        bind(0);
        int n = 8, w = width / n + 1, h = height / n + 1;
        for (int i = 0; i < n * n; i++) {
            int c = Color.HSVToColor(new float[] {(i * 23 + frame + touched) % 360, 0.8f, 0.9f});
            clear((i % n) * w, (i / n) * h, w, h, c);
        }
        frame += 3;
        if (names) {
            int[] all = new int[256];
            for (int i = 0; i < all.length; i++) all[i] = i + 1;
            if (gl2) GLES20.glDeleteTextures(all.length, all, 0);
            else GLES11.glDeleteTextures(all.length, all, 0);
        } else {
            bind(fbo);
            clear(0, 0, SIZE, SIZE, Color.BLACK);
        }
    }

    private void bind(int name) {
        if (names) return;
        if (gl2) GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, name);
        else GLES11Ext.glBindFramebufferOES(GLES11Ext.GL_FRAMEBUFFER_OES, name);
    }

    private void clear(int x, int y, int w, int h, int c) {
        float r = Color.red(c) / 255f, g = Color.green(c) / 255f, b = Color.blue(c) / 255f;
        if (gl2) {
            GLES20.glEnable(GLES20.GL_SCISSOR_TEST);
            GLES20.glScissor(x, y, w, h);
            GLES20.glClearColor(r, g, b, 1);
            GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT);
        } else {
            GLES11.glEnable(GLES11.GL_SCISSOR_TEST);
            GLES11.glScissor(x, y, w, h);
            GLES11.glClearColor(r, g, b, 1);
            GLES11.glClear(GLES11.GL_COLOR_BUFFER_BIT);
        }
    }

    @Override
    public boolean onTouchEvent(MotionEvent e) {
        touched += 40;
        return true;
    }
}
