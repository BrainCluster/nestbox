package org.nestbox.app

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File

/**
 * Card K7: a virtual phone's settings, in `container.json` (scratch files)
 * and on the settings screen (fake actions).
 */
@RunWith(AndroidJUnit4::class)
class SettingsTest {
    @get:Rule
    val rule = createComposeRule()

    private val app = InstrumentationRegistry.getInstrumentation().targetContext

    @Test
    fun updateKeepsTheOtherFields() {
        val dir = File(app.cacheDir, "settings-test").apply { deleteRecursively(); mkdirs() }
        try {
            Library.writeContainerJson(dir, "work", "Work", "aosp", 720, 1280, 320)
            assertEquals(Library.Settings(), Library.settings(dir))
            Library.updateContainer(dir, "Work phone", Library.Settings(gpu = false, clipboard = false))
            assertEquals(Library.Settings(gpu = false, clipboard = false), Library.settings(dir))
            val j = JSONObject(File(dir, "container.json").readText())
            assertEquals("Work phone", j.getString("name"))
            assertEquals("aosp", j.getString("rom"))
            assertEquals(320, j.getJSONObject("display").getInt("dpi"))

            // A container without container.json (`main` from nb.py) gets one.
            File(dir, "container.json").delete()
            Library.updateContainer(dir, "Main", Library.Settings(clipboard = false))
            val k = JSONObject(File(dir, "container.json").readText())
            assertEquals("settings-test", k.getString("id"))
            assertEquals(Library.Settings(gpu = true, clipboard = false), Library.settings(dir))
        } finally {
            dir.deleteRecursively()
        }
    }

    private val calls = ArrayList<String>()
    private val actions = object : SettingsActions {
        override fun save(name: String, settings: Library.Settings) { calls += "save $name $settings" }
        override fun exportLogs() { calls += "export" }
        override fun close() { calls += "close" }
    }

    @Test
    fun screenSavesWhatChanged() {
        val c = Library.Container("work", "Work", "aosp", 1)
        rule.setContent { MaterialTheme { SettingsScreen(SettingsState(c, running = true), actions) } }
        rule.onNodeWithText("Save").assertIsNotEnabled()
        rule.onNodeWithText("Changes take effect when the virtual phone starts next.").assertExists()
        rule.onNodeWithTag("settings-name").performTextReplacement("  Games ")
        rule.onNodeWithTag("settings-gpu").performClick()
        rule.onNodeWithText("Save").performClick()
        rule.onNodeWithTag("settings-clipboard").performClick()
        rule.onNodeWithText("Save").performClick()
        rule.onNodeWithText("Export logs…").performScrollTo().performClick()
        assertEquals(
            listOf(
                "save Games ${Library.Settings(gpu = false, clipboard = true)}",
                "save Games ${Library.Settings(gpu = false, clipboard = false)}",
                "export",
            ),
            calls,
        )
    }

    @Test
    fun licencesAreComplete() {
        val all = Licences.load(app)
        val names = all.map { it.name }
        for (n in listOf("Nestbox", "tar", "minisign-verify", "dev.rikka.shizuku:api", "androidx.core:core")) {
            assertTrue("$n is listed", n in names)
        }
        for (c in all) {
            assertTrue("${c.name} has a licence text", Licences.text(app, c).length > 200)
        }
        assertTrue(Licences.text(app, all.first { it.name == "Nestbox" }).contains("GNU GENERAL PUBLIC LICENSE"))
        assertTrue(Licences.text(app, all.first { it.name == "dev.rikka.shizuku:api" }).contains("RikkaW"))
    }
}
