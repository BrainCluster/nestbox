package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

class ApkCheckTest {
    @get:Rule
    val tmp = TemporaryFolder()

    private val both = listOf("arm64-v8a", "armeabi-v7a", "armeabi")
    private val kitkat = ApkCheck.System(19, listOf("armeabi-v7a", "armeabi"))
    private val lollipop = ApkCheck.System(22, both)
    private val nougat = ApkCheck.System(25, both)
    private val pie = ApkCheck.System(28, both, 17)
    private val thirteen = ApkCheck.System(33, listOf("arm64-v8a"), 23)

    private fun app(min: Int = 16, target: Int = 30, abis: Set<String> = emptySet(), v1: Boolean = true) =
        ApkCheck.App("Game", min, target, abis, v1)

    private fun t(id: Int, vararg args: Any) = UiText(id, args.toList())
    private fun list(conjunction: Int, vararg items: Any) = UiList(items.toList(), conjunction)

    @Test
    fun aPlainAppFitsEverywhere() {
        for (s in listOf(kitkat, lollipop, nougat, pie, thirteen)) assertNull(ApkCheck.problem(app(), s))
    }

    @Test
    fun tooNewForTheSystem() {
        val p = ApkCheck.problem(app(min = 26), nougat)!!
        assertEquals(t(R.string.apk_needs_android, "Game", "Android 8.0 (API 26)", "Android 7.1 (API 25)"), p)
    }

    @Test
    fun thirtyTwoBitOnlyOnASixtyFourBitOnlySystem() {
        val p = ApkCheck.problem(app(abis = setOf("armeabi-v7a")), thirteen)!!
        assertEquals(t(R.string.apk_only_32bit, "Game", "Android 13, API 33"), p)
        assertNull(ApkCheck.problem(app(abis = setOf("armeabi-v7a")), pie))
        assertNull(ApkCheck.problem(app(abis = setOf("armeabi")), kitkat))
    }

    @Test
    fun sixtyFourBitOnlyOnKitKat() {
        val p = ApkCheck.problem(app(abis = setOf("arm64-v8a")), kitkat)!!
        assertEquals(R.string.apk_only_64bit, p.id)
    }

    @Test
    fun intelOnlyFitsNowhere() {
        val p = ApkCheck.problem(app(abis = setOf("x86", "x86_64")), pie)!!
        assertEquals(
            t(
                R.string.apk_no_arm_code,
                "Game",
                list(R.string.apk_list_and, t(R.string.apk_abi_x86, "x86"), t(R.string.apk_abi_x86, "x86_64")),
            ),
            p,
        )
        assertNull(ApkCheck.hint(app(abis = setOf("x86")), emptyList(), listOf(pie), listOf(kitkat, thirteen)))
    }

    @Test
    fun appWithBothArmsFitsBoth() {
        val a = app(abis = setOf("x86", "armeabi-v7a", "arm64-v8a"))
        assertNull(ApkCheck.problem(a, kitkat))
        assertNull(ApkCheck.problem(a, thirteen))
    }

    @Test
    fun v2OnlySignatureBefore7() {
        val a = app(v1 = false)
        assertEquals(R.string.apk_v2_only, ApkCheck.problem(a, lollipop)!!.id)
        assertNull(ApkCheck.problem(a, nougat))
    }

    @Test
    fun oldTargetIsRefusedOnlyFromAndroid14() {
        assertNull(ApkCheck.problem(app(target = 19), thirteen))
        val fourteen = ApkCheck.System(34, listOf("arm64-v8a"), 23)
        assertEquals(R.string.apk_old_target, ApkCheck.problem(app(target = 19), fourteen)!!.id)
    }

    @Test
    fun hintPrefersTheUsersOtherPhones() {
        val a = app(min = 26)
        assertEquals(
            t(R.string.apk_hint_phone, "\"Pie\""),
            ApkCheck.hint(a, listOf("Old" to kitkat, "Pie" to pie), listOf(thirteen), emptyList()),
        )
        assertEquals(
            t(
                R.string.apk_hint_make_phone,
                t(R.string.apk_android_versions, list(R.string.apk_list_or, "9", "13")),
            ),
            ApkCheck.hint(a, listOf("Old" to kitkat), listOf(pie, thirteen, nougat), emptyList()),
        )
        assertEquals(
            t(
                R.string.apk_hint_get_system,
                t(R.string.apk_android_versions, list(R.string.apk_list_or, "9")),
            ),
            ApkCheck.hint(app(min = 26, abis = setOf("armeabi-v7a")), emptyList(), listOf(nougat), listOf(pie, thirteen)),
        )
    }

    @Test
    fun catalogAbis() {
        val e = RomCatalog.entries.associateBy { it.androidApi }
        assertEquals(listOf("armeabi-v7a", "armeabi"), e.getValue(19).abis)
        assertTrue("armeabi-v7a" in e.getValue(25).abis)
        assertEquals(listOf("arm64-v8a"), e.getValue(33).abis)
    }

    @Test
    fun buildPropAbis() {
        assertEquals(listOf("armeabi-v7a", "armeabi"), ApkCheck.abisFromBuildProp(listOf("ro.product.cpu.abi=armeabi-v7a", "ro.product.cpu.abi2=armeabi")))
        assertEquals(
            both,
            ApkCheck.abisFromBuildProp(listOf("ro.product.cpu.abi=arm64-v8a", "ro.product.cpu.abilist=arm64-v8a,armeabi-v7a,armeabi")),
        )
        // Android 12 and newer: under ro.system., with an empty 32-bit list.
        assertEquals(
            listOf("arm64-v8a"),
            ApkCheck.abisFromBuildProp(
                listOf("ro.system.product.cpu.abilist=arm64-v8a", "ro.system.product.cpu.abilist32=", "ro.product.cpu.abi=arm64-v8a"),
            ),
        )
    }

    @Test
    fun pmCodes() {
        assertEquals(
            t(R.string.apk_needs_android, t(R.string.apk_the_app), "Android 11 (API 30)", "Android 7.1 (API 25)"),
            ApkCheck.pmFailure("Failure [INSTALL_FAILED_OLDER_SDK: Requires newer sdk version #30 (current version is #25)]", null, nougat)
        )
        assertEquals(
            t(R.string.apk_pm_google_library, "Game", "com.google.android.maps"),
            ApkCheck.pmFailure(
                "Failure [INSTALL_FAILED_MISSING_SHARED_LIBRARY: Package couldn't be installed: requires unavailable shared library com.google.android.maps; failing!]",
                app(), nougat,
            ),
        )
        assertEquals(t(R.string.apk_pm_newer_installed, "Game"), ApkCheck.pmFailure("Failure [INSTALL_FAILED_VERSION_DOWNGRADE]", app(), nougat))
        assertEquals(
            t(R.string.apk_pm_refused, "INSTALL_FAILED_SOMETHING_NEW"),
            ApkCheck.pmFailure("Failure [INSTALL_FAILED_SOMETHING_NEW]", app(), nougat),
        )
        assertEquals(
            t(R.string.apk_pm_still_starting),
            ApkCheck.pmFailure("Error: Could not access the Package Manager.  Is the system running?", app(), nougat),
        )
        assertEquals(t(R.string.apk_pm_too_long), ApkCheck.pmFailure("\n(timed out after 300 s)", app(), nougat))
        assertEquals(t(R.string.apk_pm_no_answer), ApkCheck.pmFailure("", app(), nougat))
    }

    @Test
    fun pmFlags() {
        assertEquals(listOf("-r", "-d", "-f"), ApkCheck.pmFlags(testOnly = false))
        assertEquals(listOf("-r", "-d", "-t", "-f"), ApkCheck.pmFlags(testOnly = true))
        assertEquals(listOf("-r", "-d"), ApkCheck.pmFlags(testOnly = false, internal = false))
        assertTrue(ApkCheck.unknownOption("Error: Unknown option: -f"))
        assertFalse(ApkCheck.unknownOption("Failure [INSTALL_FAILED_OLDER_SDK]"))
    }

    @Test
    fun pmSuccess() {
        assertTrue(ApkCheck.pmSucceeded("Success\n"))
        assertTrue(ApkCheck.pmSucceeded("\tpkg: /data/local/tmp/a.apk\nSuccess\n"))
        // Android 11 and newer: SELinux noise before it, on the same line.
        assertTrue(ApkCheck.pmSucceeded("Unknown class fileUnknown class fileSuccess"))
        assertFalse(ApkCheck.pmSucceeded("Failure [INSTALL_FAILED_NO_MATCHING_ABIS: res=-113]"))
        assertFalse(ApkCheck.pmSucceeded(""))
    }

    private fun zip(vararg names: String): File {
        val f = tmp.newFile()
        ZipOutputStream(f.outputStream()).use { z ->
            for (n in names) {
                z.putNextEntry(ZipEntry(n))
                z.write(1)
                z.closeEntry()
            }
        }
        return f
    }

    @Test
    fun archiveFacts() {
        val a = ApkCheck.archive(zip("AndroidManifest.xml", "classes.dex", "lib/armeabi-v7a/libgame.so", "lib/x86/libgame.so", "META-INF/CERT.RSA"))
        assertTrue(a.isZip && a.hasManifest && a.v1Signed)
        assertEquals(setOf("armeabi-v7a", "x86"), a.nativeAbis)
        assertFalse(ApkCheck.archive(zip("AndroidManifest.xml", "META-INF/com/android/build/gradle/app-metadata.properties")).v1Signed)

        val bundle = ApkCheck.archive(zip("manifest.json", "base.apk", "config.arm64_v8a.apk"))
        assertEquals(t(R.string.apk_app_bundle), ApkCheck.notAnApp(bundle))
        val text = tmp.newFile().apply { writeText("hello") }
        assertEquals(t(R.string.apk_not_app), ApkCheck.notAnApp(ApkCheck.archive(text)))
    }
}
