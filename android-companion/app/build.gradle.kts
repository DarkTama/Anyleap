plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.compose.compiler)
}

android {
    namespace = "dev.anyleap.companion"
    compileSdk = 37
    defaultConfig {
        applicationId = "dev.anyleap.companion"
        minSdk = 29
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"
        ndk { abiFilters += "arm64-v8a" }
        // Only read when minification is turned on: keeps the class the desktop starts over adb.
        proguardFiles("proguard-rules.pro")
    }
    buildFeatures { compose = true }
}

// The Rust core: arm64 library into jniLibs, Kotlin bindings into build/generated/uniffi.
val repoRoot: File = rootDir.parentFile
val uniffiDir = layout.buildDirectory.dir("generated/uniffi")

val cargoNdk = tasks.register<Exec>("cargoNdk") {
    workingDir = repoRoot
    commandLine(
        "cargo", "ndk", "-t", "arm64-v8a", "-o", file("src/main/jniLibs").absolutePath,
        "build", "-p", "anyleap-proto", "--features", "ffi", "--release", "--locked",
    )
}

val buildRustLib = tasks.register<Exec>("buildRustLib") {
    dependsOn(cargoNdk)
    workingDir = repoRoot
    commandLine(
        "cargo", "run", "-p", "anyleap-proto", "--features", "cli", "--bin", "uniffi-bindgen", "--locked", "--",
        "generate", "--library", "target/aarch64-linux-android/release/libanyleap_proto.so",
        "--language", "kotlin", "--no-format", "--out-dir", uniffiDir.get().asFile.absolutePath,
    )
}

tasks.named("preBuild") { dependsOn(buildRustLib) }

androidComponents {
    onVariants { it.sources.java?.addStaticSourceDirectory("build/generated/uniffi") }
}

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.material3)
    implementation(libs.activity.compose)
    implementation(libs.core.ktx)
    implementation(libs.lifecycle.compose)
    // UniFFI's Kotlin bindings call the library through JNA.
    implementation(variantOf(libs.jna) { artifactType("aar") })
    implementation(libs.coroutines.android)
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.view)
    implementation(libs.zxing.cpp)
    testImplementation(libs.junit)
    testImplementation(libs.org.json)
}
