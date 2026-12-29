package org.nestbox.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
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
}
