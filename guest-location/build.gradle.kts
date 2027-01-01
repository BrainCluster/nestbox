// NestboxLocation: the guest system's "network" location provider
// (docs/specs/gps.md section 5). Like NestboxNet it is not installed on the
// phone; the host app copies it into every container's /system/priv-app
// (GuestFiles.kt). Java only.
plugins {
    alias(libs.plugins.android.application)
}

android {
    namespace = "org.nestbox.guest.location"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.nestbox.guest.location"
        minSdk = 19
        targetSdk = 25
        versionCode = 1
        versionName = "1"
    }

    // AOSP's public test platform key, as NestboxNet's for Android 11 and
    // later (guest-net/build.gradle.kts). The guest takes a location provider
    // only from an app with its own signature (up to Android 10), and the app
    // shares the system's uid. Not a secret.
    signingConfigs {
        create("aospPlatform") {
            storeFile = file("../guest-net/aosp-platform-test.p12")
            storePassword = "android"
            keyAlias = "platform"
            keyPassword = "android"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("aospPlatform")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }

    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }

    lint {
        disable += "ExpiredTargetSdkVersion"
        abortOnError = false
    }
}

dependencies {
    compileOnly(project(":guest-net-stubs"))
}
