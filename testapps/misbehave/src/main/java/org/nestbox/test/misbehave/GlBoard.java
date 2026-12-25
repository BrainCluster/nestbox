package org.nestbox.test.misbehave;

import android.content.Context;
import android.graphics.Color;
import android.opengl.GLES11;
import android.opengl.GLES11Ext;
import android.opengl.GLES20;
import android.opengl.GLSurfaceView;
import android.view.MotionEvent;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.FloatBuffer;

import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;

/**
 * Coloured squares drawn with GL ES 1 ("gl1...") or 2 ("gl2..."), with
 * something a renderer can trip over: "names" deletes texture names it never
 * made, "fbo" leaves a black framebuffer object of its own bound when the
 * frame ends, "arrays" draws with a vertex array enabled whose description the driver
 * refuses, so that it has no data, "empty" draws no indices at all,
 * "limits" fails if there are more vertex arrays than the guest's library keeps.
 */
class GlBoard extends GLSurfaceView implements GLSurfaceView.Renderer {
    private static final int SIZE = 64;

    private final boolean gl2, names, arrays, empty, limits;
    private volatile int touched;
    private int frame, width, height, fbo;

    GlBoard(Context c, String mode) {
        super(c);
        gl2 = mode.startsWith("gl2");
        names = mode.endsWith("names");
        arrays = mode.endsWith("arrays");
        empty = mode.endsWith("empty");
        limits = mode.endsWith("limits");
        setEGLContextClientVersion(gl2 ? 2 : 1);
        setRenderer(this);
    }

    @Override
    public void onSurfaceCreated(GL10 gl, EGLConfig config) {
        if ((arrays || empty) && gl2) program();
        if (limits) limits();
        if (names || arrays || empty || limits) return;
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

    /** Skia, too, switches off every array up to the limit; the library's list has 16. */
    private static void limits() {
        int[] max = new int[1];
        GLES20.glGetIntegerv(GLES20.GL_MAX_VERTEX_ATTRIBS, max, 0);
        if (max[0] < 8 || max[0] > 16) throw new IllegalStateException("GL_MAX_VERTEX_ATTRIBS is " + max[0]);
        for (int i = 0; i < max[0]; i++) GLES20.glDisableVertexAttribArray(i);
        int error = GLES20.glGetError();
        if (error != 0) throw new IllegalStateException("glDisableVertexAttribArray: " + error);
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
        } else if (arrays) {
            triangle();
        } else if (empty) {
            nothing();
        } else {
            bind(fbo);
            clear(0, 0, SIZE, SIZE, Color.BLACK);
        }
    }

    private final FloatBuffer corners = ByteBuffer.allocateDirect(36)
            .order(ByteOrder.nativeOrder()).asFloatBuffer().put(new float[] {-.1f, -.1f, .1f, -.1f, 0, .1f, 0, 0, 0});
    private final ByteBuffer order = ByteBuffer.allocateDirect(3).put(new byte[] {0, 1, 2});

    /** A small one, with an array the driver refuses: colours of 3 values, and a type that is none. */
    private void triangle() {
        corners.position(0);
        order.position(0);
        if (gl2) {
            GLES20.glDisable(GLES20.GL_SCISSOR_TEST);
            GLES20.glEnableVertexAttribArray(0);
            GLES20.glEnableVertexAttribArray(1);
            GLES20.glVertexAttribPointer(1, 2, GLES20.GL_FLOAT_VEC2, false, 0, corners);
            GLES20.glVertexAttribPointer(0, 2, GLES20.GL_FLOAT, false, 0, corners);
            GLES20.glDrawArrays(GLES20.GL_TRIANGLES, 0, 3);
            GLES20.glDrawElements(GLES20.GL_TRIANGLES, 3, GLES20.GL_UNSIGNED_BYTE, order);
        } else {
            GLES11.glDisable(GLES11.GL_SCISSOR_TEST);
            GLES11.glEnableClientState(GLES11.GL_VERTEX_ARRAY);
            GLES11.glEnableClientState(GLES11.GL_COLOR_ARRAY);
            GLES11.glColorPointer(3, GLES11.GL_FLOAT, 0, corners);
            GLES11.glVertexPointer(2, GLES11.GL_FLOAT, 0, corners);
            GLES11.glDrawArrays(GLES11.GL_TRIANGLES, 0, 3);
            GLES11.glDrawElements(GLES11.GL_TRIANGLES, 3, GLES11.GL_UNSIGNED_BYTE, order);
        }
    }

    private static void program() {
        int p = GLES20.glCreateProgram();
        String[] source = {"attribute vec4 a; attribute vec4 b; varying vec4 c;"
                + "void main() { gl_Position = a; c = b; }",
                "precision mediump float; varying vec4 c; void main() { gl_FragColor = c; }"};
        for (int i = 0; i < 2; i++) {
            int s = GLES20.glCreateShader(i == 0 ? GLES20.GL_VERTEX_SHADER : GLES20.GL_FRAGMENT_SHADER);
            GLES20.glShaderSource(s, source[i]);
            GLES20.glCompileShader(s);
            GLES20.glAttachShader(p, s);
        }
        GLES20.glBindAttribLocation(p, 0, "a");
        GLES20.glBindAttribLocation(p, 1, "b");
        GLES20.glLinkProgram(p);
        GLES20.glUseProgram(p);
    }

    /** No indices, so no vertex may be read; the stride puts those before the first far outside the array. */
    private void nothing() {
        final int far = 0x30000000;
        corners.position(0);
        order.position(0);
        if (gl2) {
            GLES20.glEnableVertexAttribArray(0);
            GLES20.glVertexAttribPointer(0, 2, GLES20.GL_FLOAT, false, far, corners);
            GLES20.glDrawElements(GLES20.GL_TRIANGLES, 0, GLES20.GL_UNSIGNED_BYTE, order);
        } else {
            GLES11.glEnableClientState(GLES11.GL_VERTEX_ARRAY);
            GLES11.glVertexPointer(2, GLES11.GL_FLOAT, far, corners);
            GLES11.glDrawElements(GLES11.GL_TRIANGLES, 0, GLES11.GL_UNSIGNED_BYTE, order);
        }
    }

    private void bind(int name) {
        if (names || arrays || empty || limits) return;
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
