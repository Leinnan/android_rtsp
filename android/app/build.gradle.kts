plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

android {
    namespace = "com.crayen.rtspcamera"
    compileSdk = 37
    defaultConfig {
        applicationId = "com.crayen.rtspcamera"
        minSdk = 26
        // API 37 puts local network access behind a new permission.
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    sourceSets {
        getByName("main") {
            // Written by build-android.sh.
            kotlin.directories += "../generated/kotlin"
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_11)
    }
}

// Without the native part the app would build and then crash at launch.
val nativeLibraries = file("src/main/jniLibs")
val checkNativeLibraries = tasks.register("checkNativeLibraries") {
    val libraries = nativeLibraries
    doLast {
        check(libraries.isDirectory) { "Run ./build-android.sh first: it builds the Rust part." }
    }
}
tasks.named("preBuild") { dependsOn(checkNativeLibraries) }

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.compose.ui)
    implementation(libs.activity.compose)
    implementation(libs.core.ktx)
    implementation(libs.lifecycle.runtime.compose)
    implementation(libs.lifecycle.service)
    implementation(libs.camerax.camera2)
    implementation(libs.camerax.lifecycle)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.zxing.core)
    testImplementation(libs.junit)
}
