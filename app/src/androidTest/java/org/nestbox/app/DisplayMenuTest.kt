package org.nestbox.app

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.click
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** The floating panel over a virtual phone's screen (display-input.md section 13). */
@RunWith(AndroidJUnit4::class)
class DisplayMenuTest {
    @get:Rule
    val rule = createComposeRule()

    private val calls = ArrayList<String>()

    private val actions = object : DisplayMenuActions {
        override fun guestKey(code: Int) { calls += "key $code" }
        override fun installApp() { calls += "install" }
        override fun installPhoneApp(pkg: String) { calls += "phone $pkg" }
        override fun screenshot() { calls += "screenshot" }
        override fun stats() { calls += "stats" }
        override fun toggleFpsHud() { calls += "fps" }
        override fun openSettings() { calls += "settings" }
        override fun backToNestbox() { calls += "back" }
        override fun stop() { calls += "stop" }
    }

    private var open by mutableStateOf(false)
    private var api = 22

    private fun show() {
        rule.setContent {
            MaterialTheme { DisplayMenu(open, { open = it }, DisplayMenuState("Games", api, containerId = "games"), actions) }
        }
    }

    private fun openMenu() {
        rule.onNodeWithTag("menu-handle").performClick()
        rule.onNodeWithTag("menu-panel").assertExists()
    }

    private fun openTab(name: String) {
        openMenu()
        rule.onNodeWithTag("panel-tab-$name").performClick()
    }

    @Test
    fun theHandleOpensItAndTheScrimClosesIt() {
        show()
        rule.onNodeWithTag("menu-panel").assertDoesNotExist()
        openMenu()
        rule.onNodeWithText("Games").assertExists()
        // The first row names the Android version and the container id.
        rule.onNodeWithText("Android 5.1 · games").assertExists()
        // The handle hides while the menu is open.
        rule.onNodeWithTag("menu-handle").assertDoesNotExist()
        // Beside the panel, which covers the scrim's middle.
        rule.onNodeWithTag("menu-scrim").performTouchInput { click(Offset(width - 10f, height / 2f)) }
        rule.onNodeWithTag("menu-panel").assertDoesNotExist()
        rule.onNodeWithTag("menu-handle").assertExists()
        assertEquals(emptyList<String>(), calls)
    }

    @Test
    fun theSystemTabHasTheKeysAndControls() {
        show()
        openMenu()
        // The card starts on the System tab.
        rule.onNodeWithTag("panel-tab-system").assertExists()
        rule.onNodeWithTag("panel-close").performClick()
        rule.onNodeWithTag("menu-panel").assertDoesNotExist()
        val keys = listOf(
            "panel-back" to "key ${GuestKeys.BACK}",
            "panel-home" to "key ${GuestKeys.HOME}",
            "panel-recents" to "key ${GuestKeys.APP_SWITCH}",
        )
        for ((tag, call) in keys) {
            openMenu()
            rule.onNodeWithTag(tag).performClick()
            rule.onNodeWithTag("menu-panel").assertDoesNotExist()
            assertEquals(call, calls.last())
        }
        openMenu()
        rule.onNodeWithTag("panel-volume-up").performClick()
        assertEquals("key 115", calls.last())
        rule.onNodeWithTag("panel-volume-down").performClick()
        assertEquals("key 114", calls.last())
        rule.onNodeWithTag("panel-power").performClick()
        assertEquals("key 116", calls.last())
        rule.onNodeWithTag("panel-console").performClick()
        rule.onNodeWithTag("menu-panel").assertDoesNotExist()
        assertEquals("back", calls.last())
    }

    @Test
    fun theToolsTabKeepsTheMenuActions() {
        show()
        val closing = listOf(
            "tool-install-app" to "install",
            "tool-capture" to "screenshot",
            "tool-stats" to "stats",
            "tool-settings" to "settings",
        )
        for ((tag, call) in closing) {
            openTab("tools")
            rule.onNodeWithTag(tag).performClick()
            rule.onNodeWithTag("menu-panel").assertDoesNotExist()
            assertEquals(call, calls.last())
        }
        // The FPS display switch keeps the card open.
        openTab("tools")
        rule.onNodeWithTag("tool-fps").performClick()
        assertEquals("fps", calls.last())
        rule.onNodeWithTag("menu-panel").assertExists()
        assertEquals(closing.size + 1, calls.size)
    }

    @Test
    fun theAppsTabListsThePhonesApps() {
        show()
        openTab("apps")
        rule.onNodeWithTag("phone-apps-search").assertExists()
    }

    @Test
    fun stoppingAsksFirst() {
        show()
        openMenu()
        rule.onNodeWithTag("panel-stop").performClick()
        rule.onNodeWithText("Stop Games?").assertExists()
        rule.onNodeWithText("Cancel").performClick()
        assertEquals(emptyList<String>(), calls)
        rule.onNodeWithTag("panel-stop").performClick()
        rule.onNodeWithTag("confirm-stop").performClick()
        assertEquals(listOf("stop"), calls)
        rule.onNodeWithTag("menu-panel").assertDoesNotExist()
    }

    @Test
    fun noRecentAppsOnAndroid44() {
        // Its key layout has no APP_SWITCH.
        api = 19
        show()
        openMenu()
        rule.onNodeWithTag("panel-home").assertExists()
        rule.onNodeWithTag("panel-recents").assertDoesNotExist()
    }
}
