package org.nestbox.app

import android.content.res.Configuration
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Test
import org.junit.runner.RunWith

/** The Chinese resources and the localised context used on Android 10-12. */
@RunWith(AndroidJUnit4::class)
class AppLanguageTest {
    @Test
    fun localizedContextsUseTheChosenLanguage() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        assertEquals(
            "Start",
            AppLanguageStore.localizedContext(context, AppLanguage.English).getString(R.string.action_start),
        )
        assertEquals(
            "启动",
            AppLanguageStore.localizedContext(context, AppLanguage.Chinese).getString(R.string.action_start),
        )
        assertSame(context, AppLanguageStore.localizedContext(context, AppLanguage.System))
    }

    /** Rotation, dark mode, text size and density must keep following the phone. */
    @Test
    fun onlyTheLanguageIsOverridden() {
        assertNull(AppLanguageStore.overrides(AppLanguage.System))
        for (language in listOf(AppLanguage.Chinese, AppLanguage.English)) {
            val c = AppLanguageStore.overrides(language)!!
            assertEquals(1, c.locales.size())
            assertEquals(Configuration.ORIENTATION_UNDEFINED, c.orientation)
            assertEquals(Configuration.SCREEN_WIDTH_DP_UNDEFINED, c.screenWidthDp)
            assertEquals(Configuration.UI_MODE_TYPE_UNDEFINED or Configuration.UI_MODE_NIGHT_UNDEFINED, c.uiMode)
            assertEquals(Configuration.DENSITY_DPI_UNDEFINED, c.densityDpi)
            assertEquals(0f, c.fontScale)
        }
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val phone = context.resources.configuration
        val chinese = AppLanguageStore.localizedContext(context, AppLanguage.Chinese).resources.configuration
        assertEquals(phone.orientation, chinese.orientation)
        assertEquals(phone.uiMode, chinese.uiMode)
        assertEquals(phone.fontScale, chinese.fontScale)
        assertEquals(phone.densityDpi, chinese.densityDpi)
    }

    @Test
    fun listsUseTheLanguage() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val english = AppLanguageStore.localizedContext(context, AppLanguage.English)
        val chinese = AppLanguageStore.localizedContext(context, AppLanguage.Chinese)
        val abis = UiList(
            listOf(UiText(R.string.apk_abi_arm64), UiText(R.string.apk_abi_arm32)),
            R.string.apk_list_and,
        )
        assertEquals("64-bit ARM and 32-bit ARM", english.getString(abis))
        assertEquals("64 位 ARM 和 32 位 ARM", chinese.getString(abis))
        val versions = UiList(listOf("9", "13"), R.string.apk_list_or)
        assertEquals("Android 9 or 13", english.getString(UiText(R.string.apk_android_versions, listOf(versions))))
        assertEquals("Android 9 或 13", chinese.getString(UiText(R.string.apk_android_versions, listOf(versions))))
        val three = UiList(listOf("A", "B", "C"), R.string.apk_list_or)
        assertEquals("A, B or C", english.getString(three))
        assertEquals("A、B 或 C", chinese.getString(three))
    }
}
