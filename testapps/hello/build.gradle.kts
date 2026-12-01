// A minimal launcher app for installing into the guest in tests (card X2).
// Plain Java, no libraries, so it installs on every guest from Android 4.4.
plugins {
    alias(libs.plugins.android.application)
}

android {
    namespace = "org.nestbox.test.hello"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.nestbox.test.hello"
        minSdk = 19
        targetSdk = 25
        versionCode = 1
        versionName = "1"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }

    lint {
        disable += "ExpiredTargetSdkVersion"
        abortOnError = false
    }
}
