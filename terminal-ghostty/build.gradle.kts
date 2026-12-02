plugins {
    alias(libs.plugins.android.library)
}

// Vendored MIT terminal engine (SagerNet/libghostty-android) on top of
// libghostty-vt 1.0.2: the VT parser, render state, key encoder, selection
// and a Canvas terminal view. See LICENSE-sagernet and README-LIBGHOSTTY.md.
android {
    namespace = "io.github.sagernet.libghostty"
    compileSdk = 37
    // AGP 9.5 prefers NDK 28.2, which is not installed on this host; 27.0 is
    // the toolchain that produced the current vendored engine and is supported.
    ndkVersion = "27.0.12077973"

    defaultConfig {
        minSdk = 26
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        consumerProguardFiles("consumer-rules.pro")
        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86", "x86_64")
        }
        externalNativeBuild {
            cmake {
                arguments += "-DANDROID_STL=c++_static"
            }
        }
    }

    externalNativeBuild {
        cmake {
            path("CMakeLists.txt")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlin {
        compilerOptions {
            jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
        }
    }
}
dependencies {
    api(libs.kotlinx.coroutines.core)
    testImplementation(libs.junit)
    androidTestImplementation(libs.androidx.test.ext.junit)
    androidTestImplementation(libs.androidx.test.runner)
}
