import java.util.Properties
import java.security.MessageDigest

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// T1302: worker budgets belong to Test processes, independently of the daemon.
fun testResourceProperty(name: String, fallback: Int, range: IntRange): Int {
    val raw = providers.gradleProperty(name).orElse(fallback.toString()).get()
    val value = raw.toIntOrNull()
    require(value != null && value in range) { "$name must be within ${range.first}..${range.last}" }
    return value
}

val testHeapMiB = testResourceProperty("blentTestHeapMiB", 2048, 128..16384)
val testForkEvery = testResourceProperty("blentTestForkEvery", 40, 1..1000)

// Local signing properties stay outside Git. Official release tooling verifies
// the APK against the designated public certificate (docs/release-signing.md).
val keystoreProps = Properties().apply {
    val f = rootProject.file(System.getenv("BLENT_KEYSTORE_PROPERTIES") ?: "keystore.properties")
    if (f.exists()) f.inputStream().use { load(it) }
}

val accessoryContractSources = "../../scripts/benchmarks/android-accessory-contract"
val benchmarkSources = listOf(
    "../../scripts/benchmarks/android-allocations",
    "../../scripts/benchmarks/android-accessory",
    accessoryContractSources,
)

// T2839: stable across launches; each variant's identity covers only its own
// sources plus the shared build inputs, so benchmark edits leave debug/release intact.
val buildIdentityInputs = listOf(
    "build.gradle.kts", "proguard-rules.pro", "../build.gradle.kts", "../gradle.properties",
    "../settings.gradle.kts", "../gradle/wrapper/gradle-wrapper.properties",
)
val profileVariantInputs = listOf("src/profile") + benchmarkSources
fun identityInputs(buildType: String?): List<Any> =
    listOf("src/main") + buildIdentityInputs +
        if (buildType == "profile" || buildType == "optimized") profileVariantInputs else emptyList()


android {
    namespace = "com.blent"
    compileSdk = 34

    defaultConfig {
        applicationId = "io.github.geraldo_netto.blent"
        minSdk = 27
        targetSdk = 34
        versionCode = 12
        versionName = "1.2.3"
    }

    if (keystoreProps.isNotEmpty()) {
        signingConfigs {
            create("release") {
                storeFile = rootProject.file(keystoreProps.getProperty("storeFile"))
                storePassword = keystoreProps.getProperty("storePassword")
                keyAlias = keystoreProps.getProperty("keyAlias")
                keyPassword = keystoreProps.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        create("profile") {
            initWith(getByName("debug"))
            applicationIdSuffix = ".profile"
            matchingFallbacks += listOf("debug")
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            if (keystoreProps.isNotEmpty()) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
        create("optimized") {
            initWith(getByName("release"))
            applicationIdSuffix = ".optimized"
            signingConfig = signingConfigs.getByName("debug")
            matchingFallbacks += listOf("release")
        }
    }

    sourceSets.getByName("profile").kotlin.directories.addAll(benchmarkSources)
    sourceSets.getByName("testDebug").kotlin.directories.add(accessoryContractSources)
    sourceSets.getByName("testRelease").kotlin.directories.add(accessoryContractSources)
    sourceSets.getByName("optimized").apply {
        manifest.srcFile("src/profile/AndroidManifest.xml")
        kotlin.directories.addAll(benchmarkSources)
        res.directories.add("src/profile/res")
    }
    sourceSets.getByName("testProfile").kotlin.directories.add("../../scripts/benchmarks/android-allocation-tests")
    // T959: permanent compile regression for exact disposable worker fixtures.
    // These remain test-only; never ship the simulated native factory.
    sourceSets.getByName("test").kotlin.directories.add("../../scripts/benchmarks/android-worker-tests")
    sourceSets.getByName("test").resources.directories.add("../../testdata")
    // Compiled with the normal test friend paths; executed only by tlsInteropTest.
    sourceSets.getByName("testDebug").kotlin.directories.add("src/tlsInterop/tests")
    // Exercise the isolated replay's transport lifetime in the normal suite.
    sourceSets.getByName("test").kotlin.directories.add("../../scripts/benchmarks/android-decoder/input")
    sourceSets.getByName("test").kotlin.directories.add("../../scripts/benchmarks/android-decoder/experiments")

    lint {
        // T258: a successful scan must not silently omit library checks.
        fatal += "ObsoleteLintCustomCheck"
    }

    testOptions {
        unitTests.isIncludeAndroidResources = true
    }

    buildFeatures {
        compose = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

}

// T846: Robolectric's ParcelFileDescriptor shadow accesses the JDK descriptor
// field. This opens only the test JVM; Android application permissions are unchanged.
tasks.withType<Test>().configureEach {
    jvmArgs("--add-opens=java.base/java.io=ALL-UNNAMED")
    maxHeapSize = "${testHeapMiB}m"
    forkEvery = testForkEvery.toLong()
    systemProperty("blent.test.heapMiB", testHeapMiB.toString())
}

// T846: explicit native/JVM integration suite. Ordinary JVM tests need no Rust
// executable; the normal Python tooling suite builds it offline and runs this task.
afterEvaluate {
    val unit = tasks.named<Test>("testDebugUnitTest")
    unit.configure { exclude("**/SecureConnectionInteropTest*") }
    tasks.register<Test>("tlsInteropTest") {
        dependsOn("compileDebugUnitTestKotlin", "compileDebugUnitTestJavaWithJavac",
            "processDebugUnitTestJavaRes", "generateDebugUnitTestConfig")
        testClassesDirs = unit.get().testClassesDirs
        classpath = unit.get().classpath
        systemProperties(unit.get().systemProperties)
        filter { includeTestsMatching("com.blent.connection.SecureConnectionInteropTest") }
        val fixture = providers.gradleProperty("blentTlsFixture").orElse("")
        inputs.property("nativeFixture", fixture)
        outputs.upToDateWhen { false }
        doFirst {
            require(fixture.get().isNotEmpty() && file(fixture.get()).canExecute()) {
                "tlsInteropTest requires -PblentTlsFixture=/absolute/path/to/secure_connection_fixture"
            }
            systemProperty("blent.tls.fixture", file(fixture.get()).absolutePath)
        }
    }
}

// Each variant consumes the generated Kotlin from its original producer task.
abstract class ProfileIdentityTask : DefaultTask() {
    @get:Input abstract val variantName: Property<String>
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val identitySources: ConfigurableFileCollection
    @get:Internal abstract val root: DirectoryProperty
    @get:OutputDirectory abstract val sources: DirectoryProperty

    @TaskAction fun generate() {
        val digest = MessageDigest.getInstance("SHA-256")
        val base = root.get().asFile
        identitySources.asFileTree.files.sortedBy { it.relativeTo(base).path }.forEach { input ->
            val data = input.readBytes()
            digest.update(input.relativeTo(base).path.toByteArray())
            digest.update(0.toByte())
            digest.update(data.size.toString().toByteArray())
            digest.update(0.toByte())
            digest.update(data)
        }
        val id = digest.digest().joinToString("") { "%02x".format(it) }
        val output = sources.file("com/blent/ProfileBuild.kt").get().asFile
        output.parentFile.mkdirs()
        output.writeText("package com.blent\ninternal object ProfileBuild { const val SOURCE_ID = \"$id:${variantName.get()}\" }\n")
    }
}

androidComponents.onVariants { variant ->
    val title = variant.name.replaceFirstChar { it.uppercaseChar() }
    val generate = tasks.register<ProfileIdentityTask>("generate${title}ProfileIdentity") {
        variantName.set(variant.name)
        identitySources.from(identityInputs(variant.buildType))
        root.set(rootProject.layout.projectDirectory)
    }
    variant.sources.kotlin?.addGeneratedSourceDirectory(generate, ProfileIdentityTask::sources)
}

dependencies {
    testImplementation("junit:junit:4.13.2")
    testImplementation("androidx.compose.ui:ui-test-junit4")
    testImplementation("androidx.test.espresso:espresso-idling-resource:3.7.0")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
    testImplementation("org.robolectric:robolectric:4.17")
    // 2024.02.02 ships material3 1.2.1 built against compose 1.6.x — the
    // 2024.01.00 BOM paired material3 1.1.2 with animation-core 1.6.0, which
    // crashes with NoSuchMethodError in CircularProgressIndicator.
    implementation(platform("androidx.compose:compose-bom:2024.02.02"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.activity:activity-compose:1.8.2")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.7.0")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.7.3")
}

// T1754: require the app plugin's reader to handle the selected SDK tool schemas.
tasks.register("verifySdkMetadataReader") {
    val reader = com.android.sdklib.SdkVersionInfo::class.java
    doLast {
        listOf("sdk-repository-04", "sdk-sys-img-05").forEach { schema ->
            checkNotNull(reader.getResource("/xsd/${schema}.xsd")) {
                "Android build SDK reader ${reader.protectionDomain.codeSource.location} lacks $schema"
            }
        }
    }
}
