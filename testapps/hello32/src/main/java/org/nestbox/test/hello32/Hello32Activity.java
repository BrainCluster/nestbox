package org.nestbox.test.hello32;

import android.app.Activity;
import android.opengl.GLSurfaceView;
import android.os.Bundle;
import android.util.Log;

import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;

/**
 * Card Y8: a 32-bit-only app. Logs what its native code reports (tag
 * "hello32"), then draws with GLES2 from native code every frame: the
 * whole screen in one colour, a white triangle in the middle. A test reads
 * the log and the guest's screen.
 */
public class Hello32Activity extends Activity {
    static {
        System.loadLibrary("hello32");
    }

    /** "abi=... pointer=... sum=..." from the native side. */
    static native String nativeInfo();

    static native void nativeInit();

    static native void nativeResize(int width, int height);

    static native void nativeDraw(int frame);

    /** Milliseconds the per-frame work took in frames 60 to 179, summed. */
    static native double nativeWorkMs();

    private GLSurfaceView view;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        Log.i("hello32", "native: " + nativeInfo());
        view = new GLSurfaceView(this);
        view.setEGLContextClientVersion(2);
        view.setRenderer(new GLSurfaceView.Renderer() {
            private int frame;
            private long start;

            @Override
            public void onSurfaceCreated(GL10 unused, EGLConfig config) {
                nativeInit();
            }

            @Override
            public void onSurfaceChanged(GL10 unused, int width, int height) {
                nativeResize(width, height);
            }

            @Override
            public void onDrawFrame(GL10 unused) {
                long now = System.nanoTime();
                if (frame == 60) start = now;
                nativeDraw(frame);
                if (++frame == 60) Log.i("hello32", "drew 60 frames");
                if (frame == 180) {
                    // Card Y9: a game's frame, natively and translated.
                    Log.i("hello32", String.format(java.util.Locale.ROOT, "frames 60-179: %.2f ms per frame, work %.2f ms",
                            (now - start) / 1e6 / 119, nativeWorkMs() / 120));
                }
            }
        });
        setContentView(view);
    }

    @Override
    protected void onPause() {
        super.onPause();
        view.onPause();
    }

    @Override
    protected void onResume() {
        super.onResume();
        view.onResume();
    }
}
