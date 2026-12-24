// The Cranpose demo, built through the Cranpose Gradle plugin.
//
// Everything a Cranpose application's Android build has in common — the native
// build, ABIs, Cargo profiles, JNI packaging, the framework's Java and its
// manifest contributions — lives in the plugin. What remains here is what is
// genuinely specific to this application.
plugins {
    id("com.android.application")
    id("dev.cranpose.android")
}

// The same project builds another demo when these properties name it, as
// `just android-coroflow` does.
fun demoProperty(name: String, default: String): String =
    providers.gradleProperty(name).getOrElse(default)

cranpose {
    cargoPackage.set(demoProperty("cranposeCargoPackage", "desktop-app-platform"))
    libraryName.set(demoProperty("cranposeLibraryName", "desktop_app"))
    label.set(demoProperty("cranposeLabel", "Compose Demo"))
    // More Cargo features of the package, such as `meta-entitlement` of the XR demo. They come
    // after the plugin's defaults, which an explicit value would replace.
    providers.gradleProperty("cranposeFeatures").orNull?.let { more ->
        features.set(features.get() + more.split(",").filter { it.isNotBlank() })
    }
    // The demo draws an overlay window, plays designed haptics and runs on TVs,
    // and needs nothing else optional. It posts no notifications, so it does
    // not ask to.
    services.addAll(
        demoProperty("cranposeServices", "haptics,overlay,network,television").split(",").filter { it.isNotBlank() }
    )
    // This repository declares `release-fast` in its own Cargo.toml, so its
    // demos may ask for it: a local release check builds quicker and keeps the
    // symbols a device profile or crash report needs. Continuous integration
    // builds what ships instead. The plugin defaults to `release` for every
    // application, because a profile is the application's to declare.
    releaseProfile.set(
        if (System.getenv("CI") != null || System.getenv("GITHUB_ACTIONS") != null) {
            "release"
        } else {
            "release-fast"
        }
    )
}

android {
    sourceSets.getByName("androidTest").java.srcDir("../../../../crates/cranpose/tests/android")
    namespace = "com.compose_rs.demo"
    compileSdk = 37
    testBuildType = "release"

    defaultConfig {
        applicationId = demoProperty("cranposeApplicationId", "com.compose_rs.demo")
        minSdk = 24
        targetSdk = 36
        versionCode = 1
        versionName = "1.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    buildTypes {
        release {
            if (providers.gradleProperty("cranposeRobot").orNull == "true") {
                applicationIdSuffix = ".robot"
                // The robot loses the GPU device, which a debuggable app
                // alone takes from its launch.
                isDebuggable = true
            }
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("androidx.test:core:1.7.0")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    androidTestImplementation("com.google.android.apps.common.testing.accessibility.framework:accessibility-test-framework:4.1.1")
    androidTestImplementation("com.google.guava:guava:33.8.0-android")
    androidTestImplementation("org.checkerframework:checker-qual:4.3.1")
}
