plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

// Spike S1 builds the app at several target SDK levels to compare sandbox
// rules: ./gradlew assembleDebug -PnbTargetSdk=28
// Each level gets its own application id so they can be installed side by side.
val nbTargetSdk: Int? = (findProperty("nbTargetSdk") as String?)?.toInt()

android {
    namespace = "org.nestbox.app"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.nestbox.app"
        minSdk = 29
        targetSdk = nbTargetSdk ?: 36
        versionCode = 1
        versionName = "0.0.1"
        if (nbTargetSdk != null) {
            applicationIdSuffix = ".t$nbTargetSdk"
        }
        ndk {
            abiFilters += listOf("arm64-v8a")
        }
        externalNativeBuild {
            cmake {
                // -PnbGlErrors: log host GL errors caused by guest calls.
                if (hasProperty("nbGlErrors")) arguments += "-DNB_GL_ERRORS=ON"
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
    }

    // The GPU renderer (renderer/, card G7).
    externalNativeBuild {
        cmake {
            path = file("../renderer/CMakeLists.txt")
            version = "3.31.6"
        }
    }

    packaging {
        jniLibs {
            // The loader and test programs are executables named lib*.so.
            // They must be extracted to nativeLibraryDir so they can be exec'd,
            // and must not be stripped or rewritten by the packager.
            useLegacyPackaging = true
            keepDebugSymbols += "**/*.so"
        }
    }

    lint {
        // Low target SDK variants exist only for spike S1.
        disable += "ExpiredTargetSdkVersion"
        abortOnError = false
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.material3)
    testImplementation(libs.junit)
}
