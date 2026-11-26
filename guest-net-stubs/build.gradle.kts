// Compile-time stand-ins for framework classes that the SDK hides. Never
// packaged: at run time the guest's own framework provides the real ones.
plugins {
    alias(libs.plugins.android.library)
}

android {
    namespace = "org.nestbox.guest.stubs"
    compileSdk = 36
    defaultConfig {
        minSdk = 24
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
}
