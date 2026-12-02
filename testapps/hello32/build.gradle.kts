// A 32-bit-only app for the translation tests (card Y8): its native code is
// armeabi-v7a alone, so a guest's package manager runs it in the 32-bit
// zygote, which nb-a32 translates on phones without AArch32. It draws with
// GLES2 from native code, like a game.
plugins {
    alias(libs.plugins.android.application)
}

android {
    namespace = "org.nestbox.test.hello32"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.nestbox.test.hello32"
        // The NDK's lowest; Nestbox's 4.4 ROM runs the plain hello app.
        minSdk = 21
        targetSdk = 25
        versionCode = 1
        versionName = "1"
        ndk {
            abiFilters += listOf("armeabi-v7a")
        }
    }

    externalNativeBuild {
        cmake {
            path = file("src/main/cpp/CMakeLists.txt")
            version = "3.31.6"
        }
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
