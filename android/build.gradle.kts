plugins {
    id("com.android.application") version "9.5.2"
}

android {
    namespace = "io.github.reutertu3.oxidesend"
    compileSdk = 36
    defaultConfig {
        applicationId = "io.github.reutertu3.oxidesend"
        minSdk = 30
        // 37 puts local network access behind a runtime permission we don't request yet.
        targetSdk = 36
        versionCode = (System.getenv("VERSION_CODE") ?: "1").toInt()
        versionName = System.getenv("VERSION_NAME") ?: "0.1.0"
    }
    // A fixed key lets new versions install over old ones. Without it, local builds use the debug key.
    val keystore = System.getenv("ANDROID_KEYSTORE_PATH")
    if (keystore != null) {
        signingConfigs.create("release") {
            storeFile = file(keystore)
            storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
            keyAlias = "oxidesend"
            keyPassword = storePassword
        }
    }
    buildTypes {
        getByName("release") {
            signingConfig = signingConfigs.getByName(if (keystore != null) "release" else "debug")
        }
    }
}

dependencies {
    implementation("androidx.appcompat:appcompat:1.7.1")
    // Must match the version named in the README of the android-activity crate.
    implementation("androidx.games:games-activity:4.4.0")
}
