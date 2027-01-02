package org.nestbox.app

/**
 * The systems every release carries (`nb.py` `RELEASE_EXTRA_ROMS` and
 * [Updates.ROM_ID]), offered on the Systems tab for download from the
 * latest release (docs/specs/release.md section 6). Nothing is fetched
 * until the user taps one; the package is checked like any other.
 */
object RomCatalog {
    data class Entry(
        /** The package's id, as [Library.Rom.id] once imported. */
        val id: String,
        val androidApi: Int,
        /** Android's name for the version, if it had one. */
        val codename: String?,
        val year: Int,
        /** The download's size, roughly, in MB. */
        val sizeMb: Int,
        /** Its system has 32-bit code only. */
        val only32Bit: Boolean = false,
        /** Its system runs 64-bit apps only. */
        val only64Bit: Boolean = false,
        val recommended: Boolean = false,
    ) {
        /** The app code its package manager accepts. */
        val abis: List<String>
            get() = when {
                only32Bit -> listOf("armeabi-v7a", "armeabi")
                only64Bit -> listOf(Library.ARM64)
                else -> listOf(Library.ARM64, "armeabi-v7a", "armeabi")
            }

        val url: String get() = "https://github.com/${Updates.REPO}/releases/latest/download/$id.nbrom"

        val title: String
            get() = "Android " + (Library.androidVersion(androidApi) ?: "API $androidApi") +
                (codename?.let { " $it" } ?: "")
    }

    val entries = listOf(
        Entry("nbox-4-4-arm", 19, "KitKat", 2013, 151, only32Bit = true),
        Entry("nbox-5-1-arm64", 22, "Lollipop", 2015, 232),
        Entry(Updates.ROM_ID, 25, "Nougat", 2016, 293, recommended = true),
        Entry("nbox-9-arm64", 28, "Pie", 2018, 362),
        Entry("nbox-11-arm64", 30, null, 2020, 452, only64Bit = true),
        Entry("nbox-12-arm64", 31, null, 2021, 419, only64Bit = true),
        Entry("nbox-13-arm64", 33, null, 2022, 451, only64Bit = true),
        Entry("nbox-14-arm64", 34, null, 2023, 489, only64Bit = true),
        Entry("nbox-15-arm64", 35, null, 2024, 515, only64Bit = true),
    )
}
