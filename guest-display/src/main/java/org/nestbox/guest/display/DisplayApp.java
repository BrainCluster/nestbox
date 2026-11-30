package org.nestbox.guest.display;

import android.app.Application;
import android.content.ContentResolver;
import android.content.Context;
import android.hardware.display.DisplayManager;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;
import android.view.Display;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;

/**
 * The guest's side of display rotation (docs/specs/display-input.md
 * section 11). Two files in this app's folder, which the host app reads and
 * writes directly in the container:
 *
 * - {@code rotation}: the guest screen's rotation (0 to 3, Surface.ROTATION_*),
 *   written here whenever it changes, so the host can turn its display to
 *   match;
 * - {@code request}: a rotation the host asks for when the phone is turned.
 *   It becomes the guest's user rotation with the accelerometer off; the
 *   guest's window manager still decides (an app that wants landscape gets
 *   landscape).
 *
 * The folder is /data/data/PACKAGE/files spelled out: the host follows no
 * guest symlink such as /data/user/0.
 */
public class DisplayApp extends Application implements DisplayManager.DisplayListener {
    static final String TAG = "NestboxDisplay";
    private static final long POLL_MS = 300;

    private Handler handler;
    private Display display;
    private File rotationFile;
    private File requestFile;
    private int written = -1;
    private int applied = -1;

    private final Runnable poll = new Runnable() {
        @Override
        public void run() {
            int r = readInt(requestFile);
            if (r >= 0 && r <= 3 && r != applied) {
                applied = r;
                apply(r);
            }
            report();
            handler.postDelayed(this, POLL_MS);
        }
    };

    @Override
    public void onCreate() {
        super.onCreate();
        File dir = new File("/data/data/" + getPackageName() + "/files");
        dir.mkdirs();
        // The host app writes the request file; it is this app's own file,
        // writable by all, so its owner and mode stay as the guest made them.
        dir.setReadable(true, false);
        dir.setExecutable(true, false);
        rotationFile = new File(dir, "rotation");
        requestFile = new File(dir, "request");
        try {
            if (requestFile.createNewFile() || requestFile.length() == 0) {
                write(requestFile, "-1\n");
            }
        } catch (IOException e) {
            Log.e(TAG, "cannot create " + requestFile, e);
        }
        requestFile.setReadable(true, false);
        requestFile.setWritable(true, false);

        handler = new Handler(Looper.getMainLooper());
        DisplayManager dm = (DisplayManager) getSystemService(Context.DISPLAY_SERVICE);
        display = dm.getDisplay(Display.DEFAULT_DISPLAY);
        dm.registerDisplayListener(this, handler);
        // The request may predate this process (a restart): apply it again.
        applied = -1;
        handler.post(poll);
    }

    /** The guest screen's rotation into the rotation file, if it changed. */
    private void report() {
        if (display == null) return;
        int r = display.getRotation();
        if (r == written) return;
        try {
            File tmp = new File(rotationFile.getPath() + ".tmp");
            write(tmp, r + "\n");
            tmp.setReadable(true, false);
            if (!tmp.renameTo(rotationFile)) throw new IOException("rename failed");
            written = r;
            Log.i(TAG, "rotation " + r);
        } catch (IOException e) {
            Log.e(TAG, "cannot write " + rotationFile, e);
        }
    }

    /** The host's request as the guest's user rotation. */
    private void apply(int r) {
        ContentResolver cr = getContentResolver();
        try {
            Settings.System.putInt(cr, Settings.System.ACCELEROMETER_ROTATION, 0);
            Settings.System.putInt(cr, Settings.System.USER_ROTATION, r);
            Log.i(TAG, "user rotation " + r);
        } catch (RuntimeException e) {
            Log.e(TAG, "cannot set the user rotation", e);
        }
    }

    @Override
    public void onDisplayAdded(int displayId) {
    }

    @Override
    public void onDisplayRemoved(int displayId) {
    }

    @Override
    public void onDisplayChanged(int displayId) {
        if (displayId == Display.DEFAULT_DISPLAY) report();
    }

    private static void write(File f, String text) throws IOException {
        FileOutputStream out = new FileOutputStream(f);
        try {
            out.write(text.getBytes("US-ASCII"));
        } finally {
            out.close();
        }
    }

    /** The integer in a small file, or -1. */
    private static int readInt(File f) {
        byte[] buf = new byte[16];
        int n;
        try {
            FileInputStream in = new FileInputStream(f);
            try {
                n = in.read(buf);
            } finally {
                in.close();
            }
        } catch (IOException e) {
            return -1;
        }
        if (n <= 0) return -1;
        try {
            return Integer.parseInt(new String(buf, 0, n, "US-ASCII").trim());
        } catch (Exception e) {
            return -1;
        }
    }
}
