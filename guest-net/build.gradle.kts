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
        // The Android 7.1 guest.
        minSdk = 24
        targetSdk = 25
        versionCode = 1
        versionName = "1"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Any key will do: a privileged app in /system/priv-app needs no
            // particular signature on Android 7.
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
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
