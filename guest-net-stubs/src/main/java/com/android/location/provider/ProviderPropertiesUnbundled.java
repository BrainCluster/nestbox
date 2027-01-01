package com.android.location.provider;

public final class ProviderPropertiesUnbundled {
    private ProviderPropertiesUnbundled() {}

    public static ProviderPropertiesUnbundled create(boolean requiresNetwork, boolean requiresSatellite,
            boolean requiresCell, boolean hasMonetaryCost, boolean supportsAltitude, boolean supportsSpeed,
            boolean supportsBearing, int powerRequirement, int accuracy) {
        throw new RuntimeException("stub");
    }
}
