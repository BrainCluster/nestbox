// Misbehaves on purpose, to check that tools/gametest.py notices.
// Plain Java, no libraries, so it installs on every guest from Android 4.4.
plugins {
    alias(libs.plugins.android.application)
}

android {
    namespace = "org.nestbox.test.misbehave"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.nestbox.test.misbehave"
        minSdk = 9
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
