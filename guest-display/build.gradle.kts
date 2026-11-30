// NestboxDisplay: a privileged app for the guest system (display rotation,
// docs/specs/display-input.md section 11). Like NestboxNet it is not
// installed on the phone; the host app copies it into every container's
// /system/priv-app (GuestFiles.kt), Nestbox's own ROMs included. Java only.
plugins {
    alias(libs.plugins.android.application)
}

android {
    namespace = "org.nestbox.guest.display"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.nestbox.guest.display"
        // Android 5.0 and later guests.
        minSdk = 21
        targetSdk = 25
        versionCode = 1
        versionName = "1"
    }

    // The same published key as NestboxNet (guest-net/build.gradle.kts).
    signingConfigs {
        create("public") {
            storeFile = file("../guest-net/nestboxnet-public.p12")
            storePassword = "nestboxnet"
            keyAlias = "nestboxnet"
            keyPassword = "nestboxnet"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("public")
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
