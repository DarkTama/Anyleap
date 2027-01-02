import java.net.URI
import java.security.MessageDigest

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.compose.compiler)
}

val repoRoot: File = rootDir.parentFile

// The Companion follows the desktop: versionCode = major * 10000 + minor * 100 + patch from the
// root package.json (the release workflow writes the tag there). Everything installed before this
// carries code 1, so it counts as older. A suffix such as "-rc1" is left out of the numbers.
val desktopVersion: String = Regex("\"version\"\\s*:\\s*\"([^\"]+)\"")
    .find(File(repoRoot, "package.json").readText())?.groupValues?.get(1)
    ?: throw GradleException("package.json has no version")
val desktopVersionCode: Int = run {
    val n = desktopVersion.substringBefore('-').split('.').map { it.toIntOrNull() }
    if (n.size != 3 || n.any { it == null || it < 0 }) {
        throw GradleException("package.json version \"$desktopVersion\" is not major.minor.patch")
    }
    val (major, minor, patch) = n.map { it!! }
    if (minor > 99 || patch > 99) {
        throw GradleException("version $desktopVersion: minor and patch must stay below 100 for the Companion's versionCode")
    }
    major * 10000 + minor * 100 + patch
}

// Release signing comes from the environment, only when all four are set; otherwise the release
// APK stays unsigned. The key never lives in the repository.
val signingEnv = listOf(
    "ANYLEAP_ANDROID_KEYSTORE", "ANYLEAP_ANDROID_KEYSTORE_PASSWORD",
    "ANYLEAP_ANDROID_KEY_ALIAS", "ANYLEAP_ANDROID_KEY_PASSWORD",
).map { System.getenv(it).orEmpty() }
val canSign = signingEnv.all { it.isNotEmpty() }

// The phone helper (SPEC-45) is not useful yet: in every local debug build, and in a release build
// only when asked for. Without it nothing of the helper runs.
val helperInRelease = System.getenv("ANYLEAP_HELPER") == "1"

// The phone helper shows the screen with the mirror server, the same checked file the PC runs.
// Its version and hash stand here only: the helper starts that one file and no other.
val mirrorServerVersion = "5.0.1"
val mirrorServerSha256 = "764eb6f79811d5211fe9df341120882ba9994c7a61b897d7bf3fb662e53bc536"

/** Puts the server's file into the assets: the PC's copy, or the official release file. */
abstract class MirrorServerAsset : DefaultTask() {
    @get:Input
    abstract val version: Property<String>

    @get:Input
    abstract val sha256: Property<String>

    /** May name a file that is not there. */
    @get:InputFiles
    abstract val local: ConfigurableFileCollection

    /** The licence's text, for the Licences page. */
    @get:InputFile
    abstract val license: RegularFileProperty

    @get:OutputDirectory
    abstract val output: DirectoryProperty

    @TaskAction
    fun copy() {
        val file = local.singleFile
        val bytes = if (file.exists()) {
            file.readBytes()
        } else {
            val name = "v${version.get()}"
            URI("https://github.com/Genymobile/scrcpy/releases/download/$name/scrcpy-server-$name")
                .toURL().readBytes()
        }
        val hash = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
        if (hash != sha256.get()) {
            throw GradleException("the mirror server is not the pinned version ${version.get()}: SHA-256 $hash")
        }
        output.get().file("mirror-server.bin").asFile.writeBytes(bytes)
        license.get().asFile.copyTo(output.get().file("apache-2.0.txt").asFile, overwrite = true)
    }
}

android {
    namespace = "dev.anyleap.companion"
    compileSdk = 37
    defaultConfig {
        applicationId = "dev.anyleap.companion"
        minSdk = 29
        targetSdk = 37
        versionCode = desktopVersionCode
        versionName = desktopVersion
        ndk { abiFilters += "arm64-v8a" }
        buildConfigField("String", "MIRROR_SERVER_VERSION", "\"$mirrorServerVersion\"")
        buildConfigField("String", "MIRROR_SERVER_SHA256", "\"$mirrorServerSha256\"")
        // Only read when minification is turned on: keeps the class the desktop starts over adb.
        proguardFiles("proguard-rules.pro")
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    if (canSign) {
        signingConfigs.create("release") {
            storeFile = file(signingEnv[0])
            storePassword = signingEnv[1]
            keyAlias = signingEnv[2]
            keyPassword = signingEnv[3]
        }
    }
    buildTypes {
        debug { buildConfigField("boolean", "HELPER", "true") }
        release {
            buildConfigField("boolean", "HELPER", "$helperInRelease")
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            if (canSign) signingConfig = signingConfigs.getByName("release")
        }
    }
}

// The Rust core: arm64 library into jniLibs, Kotlin bindings into build/generated/uniffi.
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
    onVariants {
        it.sources.java?.addStaticSourceDirectory("build/generated/uniffi")
        // The helper's permission and service exist only where the helper does.
        if (it.buildType == "debug" || helperInRelease) {
            it.sources.manifests.addStaticManifestFile("src/helper/AndroidManifest.xml")
            val server = tasks.register<MirrorServerAsset>("mirrorServer${it.name.replaceFirstChar(Char::uppercase)}") {
                version.set(mirrorServerVersion)
                sha256.set(mirrorServerSha256)
                local.from(File(repoRoot, "src-tauri/binaries/scrcpy-server"))
                license.set(File(repoRoot, "LICENSE"))
            }
            it.sources.assets?.addGeneratedSourceDirectory(server, MirrorServerAsset::output)
            it.sources.assets?.addStaticSourceDirectory("src/helper/assets")
        }
    }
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
