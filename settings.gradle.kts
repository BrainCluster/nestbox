pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "nestbox"
include(":app")
include(":guest-net")
include(":guest-display")
include(":guest-location")
include(":guest-net-stubs")
include(":testapps:hello")
include(":testapps:hello32")
include(":testapps:misbehave")
include(":third_party:libadb")
include(":third_party:spake2")
