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
}
