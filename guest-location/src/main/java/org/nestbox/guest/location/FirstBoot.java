package org.nestbox.guest.location;

import android.content.ContentResolver;
import android.content.Context;
import android.database.ContentObserver;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.Log;

/**
 * Turns USB debugging off again at a new guest's first boot. The ROM's
 * SdkSetup turns it on there, and it stayed on until the guest's next start
 * (nb-run's init.usb.rc); some apps do not run with it. Here because this app
 * runs from early in every boot and may change such settings.
 *
 * Once per guest, until the setup is over: what the user sets later stays.
 */
final class FirstBoot extends ContentObserver {
    private static final String TAG = "NestboxLocation";
    private static final String DONE = "nestbox_first_boot";
    /** SdkSetup's settings come one after the other, in no promised order. */
    private static final long SETTLE_MS = 5000;

    private final ContentResolver cr;
    private final Handler handler;
    private boolean finishing;

    private final Runnable finish = new Runnable() {
        @Override
        public void run() {
            cr.unregisterContentObserver(FirstBoot.this);
            try {
                Settings.Global.putInt(cr, DONE, 1);
            } catch (RuntimeException e) {
                Log.w(TAG, "cannot end the first boot", e);
            }
        }
    };

    static void keepUsbDebuggingOff(Context context) {
        ContentResolver cr = context.getContentResolver();
        try {
            if (Settings.Global.getInt(cr, DONE, 0) != 0) return;
            FirstBoot f = new FirstBoot(cr, new Handler(Looper.getMainLooper()));
            cr.registerContentObserver(Settings.Global.getUriFor(Settings.Global.ADB_ENABLED), false, f);
            cr.registerContentObserver(Settings.Global.getUriFor(Settings.Global.DEVICE_PROVISIONED), false, f);
            f.onChange(false);
        } catch (RuntimeException e) {
            Log.w(TAG, "cannot watch USB debugging", e);
        }
    }

    private FirstBoot(ContentResolver cr, Handler handler) {
        super(handler);
        this.cr = cr;
        this.handler = handler;
    }

    @Override
    public void onChange(boolean selfChange) {
        try {
            if (Settings.Global.getInt(cr, Settings.Global.ADB_ENABLED, 0) != 0) {
                Settings.Global.putInt(cr, Settings.Global.ADB_ENABLED, 0);
                Log.i(TAG, "USB debugging off");
            }
            if (!finishing && Settings.Global.getInt(cr, Settings.Global.DEVICE_PROVISIONED, 0) != 0) {
                finishing = true;
                handler.postDelayed(finish, SETTLE_MS);
            }
        } catch (RuntimeException e) {
            Log.w(TAG, "cannot turn USB debugging off", e);
        }
    }
}
