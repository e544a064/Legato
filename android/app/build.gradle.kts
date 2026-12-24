import java.io.File
import org.gradle.api.tasks.Exec

plugins {
	id("com.android.application")
	id("org.jetbrains.kotlin.android")
}

val appVersion = (
	providers
	. environmentVariable("LEGATO_VERSION")
	. orNull
	. takeIf { !it.isNullOrBlank() }
	?: "0.1.0"
)
val appVersionCode = (
	providers
	. environmentVariable("LEGATO_VERSION_CODE")
	. orNull
	?.toIntOrNull()
	?.takeIf { it > 0 }
	?: 1
)
val releaseStoreFile = providers.environmentVariable("LEGATO_KEYSTORE_FILE").orNull
val releaseStorePassword = providers.environmentVariable("LEGATO_KEYSTORE_PASSWORD").orNull
val releaseKeyAlias = providers.environmentVariable("LEGATO_KEY_ALIAS").orNull
val releaseKeyPassword = providers.environmentVariable("LEGATO_KEY_PASSWORD").orNull
val hasReleaseSigning = listOf(
	releaseStoreFile,
	releaseStorePassword,
	releaseKeyAlias,
	releaseKeyPassword,
).all { !it.isNullOrBlank() }

val interFontAssetsDir = layout.buildDirectory.dir("generated/legatoAssets").get().asFile

android {
	namespace = "io.github.e544a064.legato"
	compileSdk = 35

	sourceSets {
		getByName("main") {
			assets.srcDir(interFontAssetsDir)
		}
	}

	defaultConfig {
		applicationId = "io.github.e544a064.legato"
		minSdk = 26
		targetSdk = 35
		versionCode = appVersionCode
		versionName = appVersion
		ndk {
			abiFilters += listOf("arm64-v8a", "x86_64")
		}
	}

	signingConfigs {
		if (hasReleaseSigning) {
			create("release") {
				storeFile = file(releaseStoreFile!!)
				storePassword = releaseStorePassword
				keyAlias = releaseKeyAlias
				keyPassword = releaseKeyPassword
			}
		}
	}

	buildTypes {
		debug {
			applicationIdSuffix = ".debug"
		}
		release {
			signingConfig = signingConfigs.findByName("release")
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

	packaging {
		jniLibs {
			useLegacyPackaging = false
		}
	}
}

val rustTargets = listOf("arm64-v8a", "x86_64")
val cargoBin = File(System.getProperty("user.home"), ".cargo/bin")
val cargoCommand = File(cargoBin, "cargo").takeIf { it.exists() }?.absolutePath ?: "cargo"
val jniLibsDir = rootProject.file("app/src/main/jniLibs")

val buildRust = tasks.register<Exec>("buildRust") {
	group = "build"
	description = "Cross-compiles the Legato Android shell for the selected ABIs"
	workingDir = rootProject.projectDir.parentFile
	commandLine(
		buildList {
			add(cargoCommand)
			add("ndk")
			rustTargets.forEach {
				add("-t")
				add(it)
			}
			add("-o")
			add(jniLibsDir.absolutePath)
			add("build")
			add("--release")
			add("-p")
			add("legato-android")
		}
	)
	environment(
		"PATH",
		(listOf(cargoBin.absolutePath) + (System.getenv("PATH") ?: ""))
		. joinToString(File.pathSeparator)
	)
}

val syncInterFont = tasks.register<Copy>("syncInterFont") {
	group = "build"
	description = "Copies the Inter font used by text fields into the app assets"
	from(rootProject.file("../crates/legato-ui/assets/fonts/Inter-Regular.ttf"))
	into(File(interFontAssetsDir, "fonts"))
}

tasks.named("preBuild") {
	dependsOn(buildRust, syncInterFont)
}
