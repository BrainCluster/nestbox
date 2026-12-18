package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class GuestCrashesTest {
    @get:Rule
    val tmp = TemporaryFolder()

    private fun feed(vararg lines: String): List<GuestCrashes.Crash> {
        val p = GuestCrashes.Parser()
        return lines.mapNotNull { p.line(it) }
    }

    /** Glow Hockey (Unity 2020.3) on Android 4.4, as the guest logged it. */
    private val glowHockey = arrayOf(
        "12-18 17:05:35.480 I/dalvikvm(10366): Could not find method android.content.pm.PackageManager.isInstantApp, referenced from method com.google.android.gms.common.wrappers.PackageManagerWrapper.isCallerInstantApp",
        "12-18 17:05:35.491 E/dalvikvm(10366): Could not find class 'androidx.work.impl.background.systemjob.SystemJobService', referenced from method androidx.work.impl.Schedulers.createBestAvailableBackgroundScheduler",
        "12-18 17:05:35.515 I/dalvikvm(10366): Failed resolving Lcom/unity3d/player/f\$a; interface 600 'Landroid/view/PixelCopy\$OnPixelCopyFinishedListener;'",
        "12-18 17:05:35.515 E/dalvikvm(10366): Could not find class 'com.unity3d.player.f\$a', referenced from method com.unity3d.player.f.a",
        "12-18 17:05:35.516 W/dalvikvm(10366): Verifier rejected class Lcom/unity3d/player/f;",
        // The crash handler's own code, after the rejection: not the cause.
        "12-18 17:05:35.516 E/dalvikvm(10366): Could not find class 'dalvik.system.DelegateLastClassLoader', referenced from method com.google.android.gms.dynamite.DynamiteModule.zza",
        "12-18 17:05:35.517 E/AndroidRuntime(10366): FATAL EXCEPTION: main",
        "12-18 17:05:35.517 E/AndroidRuntime(10366): Process: com.natenai.glowhockey, PID: 10366",
        "12-18 17:05:35.517 E/AndroidRuntime(10366): java.lang.Error: FATAL EXCEPTION [main]",
        "12-18 17:05:35.517 E/AndroidRuntime(10366): Unity version     : 2020.3.8f1",
        "12-18 17:05:35.517 E/AndroidRuntime(10366): Caused by: java.lang.VerifyError: com/unity3d/player/f",
        "12-18 17:05:35.517 E/AndroidRuntime(10366): \tat com.unity3d.player.UnityPlayer.<init>(Unknown Source)",
        "12-18 17:05:35.517 E/AndroidRuntime(10366): \tat java.lang.reflect.Method.invokeNative(Native Method)",
    )

    @Test
    fun dalvikVerifyErrorNamesTheMissingAndroidClass() {
        val c = feed(*glowHockey).single()
        assertEquals("com.natenai.glowhockey", c.packageName)
        assertEquals(GuestCrashes.Kind.NEWER_ANDROID, c.kind)
        assertEquals("android.view.PixelCopy", c.missing)
    }

    @Test
    fun linesBeforeTheWatcherStartedAreOld() {
        assertTrue(feed("NBSTART 12-18 17:06:00", *glowHockey).isEmpty())
        assertEquals(1, feed("NBSTART 12-18 17:05:00", *glowHockey).size)
    }

    @Test
    fun artMissingMethod() {
        val c = feed(
            "12-18 10:00:01.000 E/AndroidRuntime( 2345): FATAL EXCEPTION: main",
            "12-18 10:00:01.000 E/AndroidRuntime( 2345): Process: com.example.app:remote, PID: 2345",
            "12-18 10:00:01.000 E/AndroidRuntime( 2345): java.lang.NoSuchMethodError: No virtual method getActiveNetwork()Landroid/net/Network; in class Landroid/net/ConnectivityManager; or its super classes",
        ).single()
        assertEquals("com.example.app", c.packageName)
        assertEquals("android.net.ConnectivityManager.getActiveNetwork", c.missing)
        assertEquals(GuestCrashes.Kind.NEWER_ANDROID, c.kind)
    }

    @Test
    fun artMissingClassAndRemovedApacheHttp() {
        assertEquals(
            "android.view.PixelCopy",
            GuestCrashes.classify("java.lang.NoClassDefFoundError: Failed resolution of: Landroid/view/PixelCopy;", emptyList())?.second,
        )
        val (kind, name) = GuestCrashes.classify(
            "Caused by: java.lang.ClassNotFoundException: Didn't find class \"org.apache.http.client.HttpClient\" on path: DexPathList",
            emptyList(),
        )!!
        assertEquals(GuestCrashes.Kind.REMOVED_FROM_ANDROID, kind)
        assertEquals("org.apache.http.client.HttpClient", name)
    }

    @Test
    fun googlePlayServices() {
        assertEquals(
            GuestCrashes.Kind.GOOGLE_SERVICES,
            GuestCrashes.classify("java.lang.NoClassDefFoundError: Failed resolution of: Lcom/google/android/gms/common/GoogleApiAvailability;", emptyList())?.first,
        )
        assertEquals(
            GuestCrashes.Kind.GOOGLE_SERVICES,
            GuestCrashes.classify("Caused by: com.google.android.gms.common.GooglePlayServicesNotAvailableException", emptyList())?.first,
        )
    }

    @Test
    fun otherCrashesStaySilent() {
        assertNull(GuestCrashes.classify("java.lang.NullPointerException: Attempt to invoke virtual method", emptyList()))
        assertNull(GuestCrashes.classify("java.lang.ClassNotFoundException: com.example.Missing", emptyList()))
        assertNull(GuestCrashes.classify("java.lang.UnsatisfiedLinkError: dlopen failed: library \"libgame.so\" not found", emptyList()))
        // A Dalvik VerifyError without a missing Android class.
        assertNull(GuestCrashes.classify("Caused by: java.lang.VerifyError: com/example/a", listOf("com.example.b")))
        assertTrue(
            feed(
                "12-18 10:00:01.000 E/AndroidRuntime( 99): FATAL EXCEPTION: main",
                "12-18 10:00:01.000 E/AndroidRuntime( 99): Process: com.example, PID: 99",
                "12-18 10:00:01.000 E/AndroidRuntime( 99): java.lang.RuntimeException: Unable to start activity",
                "12-18 10:00:01.000 E/AndroidRuntime( 99): \tat java.lang.reflect.Method.invoke(Native Method)",
            ).isEmpty(),
        )
    }

    @Test
    fun texts() {
        assertEquals(
            "Glow Hockey closed: it needs a newer Android than 4.4. Not a Nestbox bug.",
            GuestCrashes.toastText(GuestCrashes.Kind.NEWER_ANDROID, "Glow Hockey", 19),
        )
        val d = GuestCrashes.details(GuestCrashes.Kind.NEWER_ANDROID, "Glow Hockey", 19, "android.view.PixelCopy", "Your virtual phone \"Nougat\" can run it.")
        assertTrue(d, d.startsWith("Glow Hockey uses android.view.PixelCopy, a part of Android that Android 4.4 (API 19) does not have"))
        assertTrue(d, d.endsWith("not in Nestbox.\n\nYour virtual phone \"Nougat\" can run it."))
    }

    @Test
    fun installedApkInEveryLayout() {
        val app = tmp.newFolder("app")
        File(app, "com.a-1.apk").writeText("x")
        File(app, "com.b-1").mkdirs(); File(app, "com.b-1/base.apk").writeText("x")
        File(app, "~~h1==/com.c-h2==").mkdirs(); File(app, "~~h1==/com.c-h2==/base.apk").writeText("x")
        assertEquals("com.a-1.apk", GuestCrashes.installedApk(app, "com.a")?.name)
        assertEquals("com.b-1", GuestCrashes.installedApk(app, "com.b")?.parentFile?.name)
        assertEquals("com.c-h2==", GuestCrashes.installedApk(app, "com.c")?.parentFile?.name)
        assertNull(GuestCrashes.installedApk(app, "com.d"))
        assertNull(GuestCrashes.installedApk(File(app, "none"), "com.a"))
    }
}
