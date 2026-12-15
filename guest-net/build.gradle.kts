// NestboxNet: a privileged app for the guest system (card W3). It is not
// installed on the phone; the host app copies it into the container's
// /system/priv-app (GuestFiles.kt). Java only, so that it pulls no runtime
// library into the guest.
plugins {
    alias(libs.plugins.android.application)
}

android {
    namespace = "org.nestbox.guest.net"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.nestbox.guest.net"
        // Android 5.0 and later guests (card E5): NetworkAgent's
        // constructor and the calls by reflection are the same there.
        minSdk = 21
        targetSdk = 25
        versionCode = 2
        versionName = "2"
    }

    // Any key will do: a privileged app in /system/priv-app needs no
    // particular signature on Android 7. A fixed one, published here, so
    // that the host app, which carries this APK, builds the same everywhere
    // (docs/specs/release.md); Nestbox's own ROM builds it with its own.
    signingConfigs {
        create("public") {
            storeFile = file("nestboxnet-public.p12")
            storePassword = "nestboxnet"
            keyAlias = "nestboxnet"
            keyPassword = "nestboxnet"
        }
        // AOSP's public test platform key (build/target/product/security/
        // platform.pk8 and .x509.pem, android-11.0.0_r48), which signs
        // Google's emulator images and Nestbox's own ROMs (test-keys). From
        // Android 11 registering a network needs NETWORK_FACTORY, a
        // signature permission (network.md section 6). Not a secret.
        create("aospPlatform") {
            storeFile = file("aosp-platform-test.p12")
            storePassword = "android"
            keyAlias = "platform"
            keyPassword = "android"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("public")
        }
        // The same app for Android 11 and later guests (GuestFiles.kt).
        create("platform") {
            initWith(getByName("release"))
            signingConfig = signingConfigs.getByName("aospPlatform")
            matchingFallbacks += "release"
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }

    // Not in the APK: AGP's dependency list, encrypted for Google Play with
    // a random key, would make every build differ (docs/specs/release.md).
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }

    lint {
        // Targets an old SDK on purpose: it runs on the Android 7.1 guest.
        disable += "ExpiredTargetSdkVersion"
        abortOnError = false
    }
}

dependencies {
    // Hidden framework classes, for compiling only (see stubs/).
    compileOnly(project(":guest-net-stubs"))
}
