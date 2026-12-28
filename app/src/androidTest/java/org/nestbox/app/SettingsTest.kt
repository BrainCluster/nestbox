package org.nestbox.app

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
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
 * Cards K7 and K8: a virtual phone's settings and screen, in
 * `container.json` (scratch files) and on the settings screen (fake actions).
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
            Library.writeContainerJson(dir, "work", "Work", "aosp", Library.Screen.DEFAULT)
            assertEquals(Library.Settings(), Library.settings(dir))
            assertEquals(Library.Screen.DEFAULT, Library.screen(dir))
            val big = Library.Screen(1080, 1920, 420)
            Library.updateContainer(dir, "Work phone", Library.Settings(gpu = false, clipboard = false), big)
            assertEquals(Library.Settings(gpu = false, clipboard = false), Library.settings(dir))
            assertEquals(big, Library.screen(dir))
            // Ad servers are blocked unless the user turns it off.
            assertTrue(Library.Settings().blockAds)
            Library.updateContainer(dir, "Work phone", Library.Settings(blockAds = false), big)
            assertEquals(Library.Settings(blockAds = false), Library.settings(dir))
            // Motion sensors follow the phone unless the user chooses otherwise.
            assertEquals(Library.Settings.SENSORS_HOST, Library.Settings().sensors)
            Library.updateContainer(dir, "Work phone", Library.Settings(sensors = Library.Settings.SENSORS_OFF), big)
            assertEquals(Library.Settings(sensors = Library.Settings.SENSORS_OFF), Library.settings(dir))
            Library.updateContainer(dir, "Work phone", Library.Settings(sensors = Library.Settings.SENSORS_SIMULATED), big)
            assertEquals(Library.Settings(sensors = Library.Settings.SENSORS_SIMULATED), Library.settings(dir))
            Library.updateContainer(dir, "Work phone", Library.Settings(gpu = false, clipboard = false), big)
            val j = JSONObject(File(dir, "container.json").readText())
            assertEquals("Work phone", j.getString("name"))
            assertEquals("aosp", j.getString("rom"))
            assertEquals(420, j.getJSONObject("display").getInt("dpi"))
            assertEquals(1080, j.getJSONObject("display").getInt("width"))

            // A container without container.json (`main` from nb.py) gets one.
            File(dir, "container.json").delete()
            assertEquals(Library.Screen.DEFAULT, Library.screen(dir))
            Library.updateContainer(dir, "Main", Library.Settings(clipboard = false), Library.Screen.DEFAULT)
            val k = JSONObject(File(dir, "container.json").readText())
            assertEquals("settings-test", k.getString("id"))
            assertEquals(Library.Settings(gpu = true, clipboard = false), Library.settings(dir))

            // A screen out of range in the file reads as the default (card K8).
            File(dir, "container.json").writeText(
                k.put("display", JSONObject().put("width", 99).put("height", 1280).put("dpi", 320)).toString(),
            )
            assertEquals(Library.Screen.DEFAULT, Library.screen(dir))
        } finally {
            dir.deleteRecursively()
        }
    }

    private val calls = ArrayList<String>()
    private val actions = object : SettingsActions {
        override fun save(name: String, settings: Library.Settings, screen: Library.Screen) {
            calls += "save $name $settings ${screen.arg}"
        }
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
        rule.onNodeWithTag("screen-1440x2560@560").performScrollTo().performClick()
        rule.onNodeWithText("Save").performClick()
        rule.onNodeWithTag("sensors-off").performScrollTo().performClick()
        rule.onNodeWithText("Save").performClick()
        // Location: the GPS mode and its position fields.
        rule.onNodeWithTag("gps-simulated").performScrollTo().performClick()
        rule.onNodeWithTag("gps-lat").performScrollTo().performTextReplacement("-33.8688")
        rule.onNodeWithTag("gps-lng").performScrollTo().performTextReplacement("-151.2093")
        rule.onNodeWithTag("gps-alt").performScrollTo().performTextReplacement("58")
        rule.onNodeWithText("Save").performScrollTo().performClick()
        rule.onNodeWithText("Export logs…").performScrollTo().performClick()
        assertEquals(
            listOf(
                "save Games ${Library.Settings(gpu = false, clipboard = true)} 720x1280@320",
                "save Games ${Library.Settings(gpu = false, clipboard = false)} 720x1280@320",
                "save Games ${Library.Settings(gpu = false, clipboard = false)} 1440x2560@560",
                "save Games ${Library.Settings(gpu = false, clipboard = false, sensors = Library.Settings.SENSORS_OFF)} 1440x2560@560",
                "save Games ${Library.Settings(gpu = false, clipboard = false, sensors = Library.Settings.SENSORS_OFF, gps = "simulated", gpsLat = -33.8688, gpsLng = -151.2093, gpsAlt = 58.0)} 1440x2560@560",
                "export",
            ),
            calls,
        )
    }

    @Test
    fun gpsLongitudeBetweenZeroAndMinusOneCanBeTyped() {
        // Typing -0.1278 goes through "-0", which parses as -0.0: the text
        // must stay as typed, not be formatted to "0" (which drops the minus).
        val c = Library.Container("work", "Work", "aosp", 1, settings = Library.Settings(gps = "simulated"))
        rule.setContent { MaterialTheme { SettingsScreen(SettingsState(c, running = true), actions) } }
        rule.onNodeWithTag("gps-lng").performScrollTo().performTextClearance()
        for (ch in "-0.1278") rule.onNodeWithTag("gps-lng").performTextInput(ch.toString())
        rule.onNodeWithTag("gps-lng").assertTextContains("-0.1278")
        rule.onNodeWithText("Save").performScrollTo().performClick()
        assertEquals(
            listOf("save Work ${Library.Settings(gps = "simulated", gpsLng = -0.1278)} 720x1280@320"),
            calls,
        )
    }

    @Test
    fun translationSwitchOnlyWhereItMatters() {
        val old = Library.Container("old", "Old", "nbox", 1, needs32Bit = true)
        var state by mutableStateOf(SettingsState(old, host32Bit = true, canTranslate32 = true))
        rule.setContent { MaterialTheme { SettingsScreen(state, actions) } }
        // A phone with 32-bit support: the user may force translation.
        rule.onNodeWithTag("settings-translate32").performScrollTo().performClick()
        rule.onNodeWithText("Save").performClick()
        assertEquals(listOf("save Old ${Library.Settings(translate32 = true)} 720x1280@320"), calls)
        // 64-bit only: always translated, said instead of asked.
        state = SettingsState(old, host32Bit = false, canTranslate32 = true)
        rule.onNodeWithTag("settings-translate32").assertDoesNotExist()
        rule.onNodeWithTag("settings-translated").assertExists()
        // A system without 32-bit code: neither.
        state = SettingsState(Library.Container("new", "New", "aosp", 2), host32Bit = true, canTranslate32 = true)
        rule.onNodeWithTag("settings-translate32").assertDoesNotExist()
        rule.onNodeWithTag("settings-translated").assertDoesNotExist()
    }

    @Test
    fun translationSettingIsSaved() {
        val dir = File(app.cacheDir, "settings-test-32").apply { deleteRecursively(); mkdirs() }
        try {
            Library.writeContainerJson(dir, "old", "Old", "nbox", Library.Screen.DEFAULT)
            assertEquals(false, Library.settings(dir).translate32)
            Library.updateContainer(dir, "Old", Library.Settings(translate32 = true), Library.Screen.DEFAULT)
            assertEquals(Library.Settings(translate32 = true), Library.settings(dir))
        } finally {
            dir.deleteRecursively()
        }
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
        // nb-a32's translator (card Y0).
        assertTrue(Licences.text(app, all.first { it.name == "Dynarmic" }).contains("merryhime"))
    }
}
