package com.android.location.provider;

import android.location.Location;
import android.os.Bundle;
import android.os.IBinder;
import android.os.WorkSource;

/** The guest's com.android.location.provider library, Android 4.4 to 13. */
public abstract class LocationProviderBase {
    public LocationProviderBase(String tag, ProviderPropertiesUnbundled properties) {
        throw new RuntimeException("stub");
    }

    public IBinder getBinder() {
        throw new RuntimeException("stub");
    }

    public void reportLocation(Location location) {
        throw new RuntimeException("stub");
    }

    // Abstract and public up to Android 9, protected with a body later.
    public abstract void onEnable();

    public abstract void onDisable();

    public abstract void onSetRequest(ProviderRequestUnbundled request, WorkSource source);

    public abstract int onGetStatus(Bundle extras);

    public abstract long onGetStatusUpdateTime();
}
