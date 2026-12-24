pluginManagement {
    repositories {
        google()
        // CI only: Google's copy of Maven Central, which itself refuses downloads (429) at times.
        // Before it, because a library is downloaded from where its description was found.
        if (System.getenv("CI") != null) maven("https://maven-central.storage-download.googleapis.com/maven2")
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        if (System.getenv("CI") != null) maven("https://maven-central.storage-download.googleapis.com/maven2")
        mavenCentral()
    }
}

rootProject.name = "ZuseAndroid"

include(":core", ":app")
