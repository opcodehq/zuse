import java.util.Properties

plugins {
    id("com.android.application")
    kotlin("android")
    kotlin("plugin.serialization")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    // JSch and Bouncy Castle ship JVM-only metadata that Android never reads.
    packaging {
        resources.excludes +=
            setOf("META-INF/versions/9/OSGI-INF/MANIFEST.MF", "META-INF/versions/*/OSGI-INF/**")
    }
    namespace = "sh.zuse.android"
    compileSdk = 36
    defaultConfig {
        // Same listing as the iPhone app on Google Play.
        applicationId = "com.zuse.sh"
        minSdk = 28
        targetSdk = 36
        // Each Play upload needs a higher versionCode: pass -PversionCode=N.
        versionCode = providers.gradleProperty("versionCode").orElse("6").get().toInt()
        versionName = providers.gradleProperty("versionName").orElse("2.1.0").get()
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }
    defaultConfig {
        val profiles =
            groovy.json.JsonSlurper().parse(rootProject.file("config/deployment-profiles.json"))
                as Map<*, *>
        val profileName = providers.gradleProperty("deploymentProfile").orElse("production").get()
        require(profileName in setOf("production", "staging")) { "Unknown deploymentProfile" }
        val profile = profiles[profileName] as Map<*, *>
        if (profileName == "staging") { applicationIdSuffix = ".staging"; versionNameSuffix = "-staging" }
        manifestPlaceholders["appLabel"] = if (profileName == "staging") "Zuse Staging" else "Zuse"
        buildConfigField("String", "DEPLOYMENT_PROFILE", "\"$profileName\"")
        buildConfigField("String", "API_URL", "\"${profile["apiUrl"]}\"")
        buildConfigField("String", "WORKOS_CLIENT_ID", "\"${profile["workosPublicClientId"]}\"")
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    testOptions.unitTests.isIncludeAndroidResources = true
    // Play upload key: read from ~/.gradle/gradle.properties (ZUSE_UPLOAD_*), never committed.
    val uploadStore = providers.gradleProperty("ZUSE_UPLOAD_STORE_FILE").orNull
    signingConfigs {
        if (uploadStore != null) {
            create("upload") {
                storeFile = file(uploadStore)
                storePassword = providers.gradleProperty("ZUSE_UPLOAD_STORE_PASSWORD").get()
                keyAlias = providers.gradleProperty("ZUSE_UPLOAD_KEY_ALIAS").get()
                keyPassword = providers.gradleProperty("ZUSE_UPLOAD_KEY_PASSWORD").get()
            }
        }
    }
    buildTypes {
        release {
            if (uploadStore != null) signingConfig = signingConfigs.getByName("upload")
            isMinifyEnabled = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
        }
    }
}

dependencies {
    implementation(project(":core"))
    implementation(fileTree(mapOf("dir" to "libs", "include" to listOf("*.aar"))))
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    androidTestImplementation("com.squareup.okhttp3:mockwebserver:4.12.0")
    implementation(platform("androidx.compose:compose-bom:2025.05.01"))
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui-tooling-preview")
    debugImplementation("androidx.compose.ui:ui-tooling")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.9.0")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.9.0")
    implementation("androidx.compose.material3.adaptive:adaptive:1.1.0")
    implementation("androidx.compose.material3.adaptive:adaptive-layout:1.1.0")
    implementation("androidx.compose.material3.adaptive:adaptive-navigation:1.1.0")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.8.1")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    // Live updates in the status bar came with this version.
    implementation("androidx.core:core-ktx:1.17.0")
    // Scrolling widgets on every Android version.
    implementation("androidx.core:core-remoteviews:1.1.0")
    implementation("com.google.firebase:firebase-messaging:25.0.1")
    implementation("io.noties.markwon:core:4.6.2")
    implementation("io.noties.markwon:inline-parser:4.6.2")
    implementation("io.noties.markwon:ext-latex:4.6.2")
    implementation("androidx.javascriptengine:javascriptengine:1.0.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-guava:1.10.2")
    implementation("io.noties.markwon:ext-tables:4.6.2")
    implementation("io.noties.markwon:ext-strikethrough:4.6.2")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.14.1")
    testImplementation("androidx.test:core:1.6.1")
    testImplementation("com.squareup.okhttp3:mockwebserver:4.12.0")
    testImplementation(platform("androidx.compose:compose-bom:2025.05.01"))
    testImplementation("androidx.compose.ui:ui-test-junit4")
    androidTestImplementation(platform("androidx.compose:compose-bom:2025.05.01"))
    androidTestImplementation("androidx.compose.ui:ui-test-junit4")
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}

// Reuse the same audited Noise channel on physical devices and the emulator.
val pairingLibraries = layout.buildDirectory.dir("generated/paired-jni")
val buildPairingNative by
    tasks.registering(Exec::class) {
        inputs.files(
            fileTree(rootProject.file("../../crates/mobile-bridge")),
            fileTree(rootProject.file("../../crates/remote")),
            fileTree(rootProject.file("../../crates/protocol/src")),
            rootProject.file("../../Cargo.toml"),
            rootProject.file("../../Cargo.lock"),
            rootProject.file("native/pairing-jni.c"),
            rootProject.file("scripts/build-pairing.py"),
        )
        outputs.dir(pairingLibraries)
        doFirst {
            val local = Properties()
            rootProject
                .file("local.properties")
                .takeIf { it.exists() }
                ?.inputStream()
                ?.use { local.load(it) }
            val sdk =
                System.getenv("ANDROID_HOME")
                    ?: System.getenv("ANDROID_SDK_ROOT")
                    ?: local.getProperty("sdk.dir")
                    ?: error("Set ANDROID_HOME or sdk.dir before building native pairing")
            val ndk = System.getenv("ANDROID_NDK_HOME") ?: "$sdk/ndk/26.3.11579264"
            commandLine(
                "python3",
                rootProject.file("scripts/build-pairing.py"),
                "--ndk",
                ndk,
                "--output",
                pairingLibraries.get().asFile,
            )
        }
    }

android.sourceSets["main"].jniLibs.srcDir(pairingLibraries)

// The unit tests answer for the cloud on this machine, where the staging profile's API is. Built
// for any other profile their requests would go to a real one.
val testedProfile = providers.gradleProperty("deploymentProfile").orElse("production").get()
tasks.withType<Test>().configureEach {
    doFirst {
        require(testedProfile == "staging") { "Run the app's unit tests with -PdeploymentProfile=staging" }
    }
}

tasks.named("preBuild").configure { dependsOn(buildPairingNative) }

// Control icons come straight from the desktop's glyphs, so the two never drift apart.
val zuseIcons = layout.buildDirectory.dir("generated/zuse-icons")
val buildIcons by
    tasks.registering(Exec::class) {
        inputs.files(
            fileTree(rootProject.file("../../crates/icons/assets/zuse")),
            fileTree(rootProject.file("../../crates/ui/assets/icons")) { include("*.svg") },
            fileTree(rootProject.file("icons")),
            rootProject.file("scripts/build-icons.py"),
        )
        outputs.dir(zuseIcons)
        commandLine(
            "python3",
            rootProject.file("scripts/build-icons.py"),
            "--output",
            zuseIcons.get().asFile,
        )
    }

android.sourceSets["main"].kotlin.srcDir(zuseIcons)

tasks.named("preBuild").configure { dependsOn(buildIcons) }

// Agents' web pages wear the same styles as on desktop.
val pageAssets = layout.buildDirectory.dir("generated/page-assets")
val copyPageAssets by
    tasks.registering(Sync::class) {
        from(rootProject.file("../../crates/markdown/src")) { include("visualization.css", "visualization-charts.js") }
        into(pageAssets.map { it.dir("native") })
    }

android.sourceSets["main"].assets.srcDir(pageAssets)

tasks.named("preBuild").configure { dependsOn(copyPageAssets) }
