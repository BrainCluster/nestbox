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
        // Releases (docs/specs/release.md): MAJOR.MINOR.PATCH, and the code
        // MAJOR * 10000 + MINOR * 100 + PATCH. The tag is v<versionName>.
        versionCode = 706
        versionName = "0.7.6"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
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
        aidl = true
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

    // Not in the APK: AGP's dependency list, encrypted for Google Play with
    // a random key, would make every build differ (docs/specs/release.md).
    dependenciesInfo {
        includeInApk = false
        includeInBundle = false
    }

    lint {
        // Low target SDK variants exist only for spike S1.
        disable += "ExpiredTargetSdkVersion"
        abortOnError = false
    }
}

// The guest system's network and display apps (guest-net/, guest-display/),
// packaged as assets and copied into the container by GuestFiles.kt.
val guestAssets = layout.buildDirectory.dir("generated/guestAssets")
val copyGuestApks = tasks.register<Copy>("copyGuestApks") {
    dependsOn(":guest-net:assembleRelease", ":guest-net:assemblePlatform", ":guest-display:assembleRelease",
        ":guest-location:assembleRelease")
    from(project(":guest-net").layout.buildDirectory.file("outputs/apk/release/guest-net-release.apk")) {
        rename { "NestboxNet.apk" }
    }
    // Signed with AOSP's test platform key, for Android 11 and later.
    from(project(":guest-net").layout.buildDirectory.file("outputs/apk/platform/guest-net-platform.apk")) {
        rename { "NestboxNet-platform.apk" }
    }
    from(project(":guest-display").layout.buildDirectory.file("outputs/apk/release/guest-display-release.apk")) {
        rename { "NestboxDisplay.apk" }
    }
    from(project(":guest-location").layout.buildDirectory.file("outputs/apk/release/guest-location-release.apk")) {
        rename { "NestboxLocation.apk" }
    }
    into(guestAssets.map { it.dir("guest") })
}
android.sourceSets.getByName("main").assets.srcDir(guestAssets)
tasks.matching { it.name.startsWith("merge") && it.name.endsWith("Assets") }
    .configureEach { dependsOn(copyGuestApks) }
// Lint reads the assets too (release builds run lint-vital tasks).
tasks.matching { it.name.contains("Lint") || it.name.startsWith("lint") }
    .configureEach { dependsOn(copyGuestApks) }

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.material3)
    implementation(libs.shizuku.api)
    implementation(libs.shizuku.provider)
    // Wireless debugging pairing (phone check): libadb from the pinned source
    // in third_party/, BouncyCastle for its certificate, Conscrypt for TLS 1.3.
    implementation(project(":third_party:libadb"))
    implementation(libs.bouncycastle.bcpkix)
    implementation(libs.conscrypt.android)
    testImplementation(libs.junit)
    testImplementation(libs.json)
    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.androidx.test.rules)
    androidTestImplementation(libs.androidx.test.ext.junit)
    androidTestImplementation(platform(libs.androidx.compose.bom))
    androidTestImplementation(libs.androidx.compose.ui.test.junit4)
    debugImplementation(libs.androidx.compose.ui.test.manifest)
}
