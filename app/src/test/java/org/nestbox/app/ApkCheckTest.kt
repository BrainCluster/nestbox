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

    @Test
    fun aPlainAppFitsEverywhere() {
        for (s in listOf(kitkat, lollipop, nougat, pie, thirteen)) assertNull(ApkCheck.problem(app(), s))
    }

    @Test
    fun tooNewForTheSystem() {
        val p = ApkCheck.problem(app(min = 26), nougat)!!
        assertEquals("Game needs Android 8.0 (API 26) or newer. This virtual phone runs Android 7.1 (API 25).", p)
    }

    @Test
    fun thirtyTwoBitOnlyOnASixtyFourBitOnlySystem() {
        val p = ApkCheck.problem(app(abis = setOf("armeabi-v7a")), thirteen)!!
        assertEquals("Game has 32-bit code only, and this virtual phone (Android 13, API 33) runs 64-bit apps only.", p)
        assertNull(ApkCheck.problem(app(abis = setOf("armeabi-v7a")), pie))
        assertNull(ApkCheck.problem(app(abis = setOf("armeabi")), kitkat))
    }

    @Test
    fun sixtyFourBitOnlyOnKitKat() {
        val p = ApkCheck.problem(app(abis = setOf("arm64-v8a")), kitkat)!!
        assertTrue(p, "64-bit code only" in p && "32-bit apps only" in p)
    }

    @Test
    fun intelOnlyFitsNowhere() {
        val p = ApkCheck.problem(app(abis = setOf("x86", "x86_64")), pie)!!
        assertTrue(p, "Intel/AMD (x86) and Intel/AMD (x86_64)" in p && "any of them" in p)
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
        assertTrue(ApkCheck.problem(a, lollipop)!!.contains("before 7.0"))
        assertNull(ApkCheck.problem(a, nougat))
    }

    @Test
    fun oldTargetIsRefusedOnlyFromAndroid14() {
        assertNull(ApkCheck.problem(app(target = 19), thirteen))
        val fourteen = ApkCheck.System(34, listOf("arm64-v8a"), 23)
        assertTrue(ApkCheck.problem(app(target = 19), fourteen)!!.contains("Android 6.0 (API 23) or newer"))
    }

    @Test
    fun hintPrefersTheUsersOtherPhones() {
        val a = app(min = 26)
        assertEquals(
            "Your virtual phone \"Pie\" can run it.",
            ApkCheck.hint(a, listOf("Old" to kitkat, "Pie" to pie), listOf(thirteen), emptyList()),
        )
        assertEquals(
            "Make a virtual phone with Android 9 or 13 to run it.",
            ApkCheck.hint(a, listOf("Old" to kitkat), listOf(pie, thirteen, nougat), emptyList()),
        )
        assertEquals(
            "Get Android 9 on the Systems tab and make a virtual phone with it.",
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
            "Game needs Android 11 (API 30) or newer. This virtual phone runs Android 7.1 (API 25).",
            ApkCheck.pmFailure("Failure [INSTALL_FAILED_OLDER_SDK: Requires newer sdk version #30 (current version is #25)]", null, nougat)
                .replace("The app", "Game"),
        )
        assertTrue(
            ApkCheck.pmFailure(
                "Failure [INSTALL_FAILED_MISSING_SHARED_LIBRARY: Package couldn't be installed: requires unavailable shared library com.google.android.maps; failing!]",
                app(), nougat,
            ).contains("Google library (com.google.android.maps)"),
        )
        assertTrue(ApkCheck.pmFailure("Failure [INSTALL_FAILED_VERSION_DOWNGRADE]", app(), nougat).contains("newer version"))
        assertTrue(ApkCheck.pmFailure("Failure [INSTALL_FAILED_SOMETHING_NEW]", app(), nougat).contains("INSTALL_FAILED_SOMETHING_NEW"))
        assertTrue(ApkCheck.pmFailure("Error: Could not access the Package Manager.  Is the system running?", app(), nougat).contains("still starting"))
        assertTrue(ApkCheck.pmFailure("\n(timed out after 300 s)", app(), nougat).contains("too long"))
        assertTrue(ApkCheck.pmFailure("", app(), nougat).contains("did not answer"))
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
        assertTrue(ApkCheck.notAnApp(bundle).contains("app bundle"))
        val text = tmp.newFile().apply { writeText("hello") }
        assertEquals("This file is not an Android app (APK).", ApkCheck.notAnApp(ApkCheck.archive(text)))
    }
}
