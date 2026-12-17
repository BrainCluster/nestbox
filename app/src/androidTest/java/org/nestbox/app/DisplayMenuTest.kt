package org.nestbox.app

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.click
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.geometry.Offset
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** The menu over a virtual phone's screen (display-input.md section 13). */
@RunWith(AndroidJUnit4::class)
class DisplayMenuTest {
    @get:Rule
    val rule = createComposeRule()

    private val calls = ArrayList<String>()

    private val actions = object : DisplayMenuActions {
        override fun guestKey(code: Int) { calls += "key $code" }
        override fun installApp() { calls += "install" }
        override fun screenshot() { calls += "screenshot" }
        override fun stats() { calls += "stats" }
        override fun openSettings() { calls += "settings" }
        override fun backToNestbox() { calls += "back" }
        override fun stop() { calls += "stop" }
    }

    private var open by mutableStateOf(false)
    private var api = 22

    private fun show() {
        rule.setContent {
            MaterialTheme { DisplayMenu(open, { open = it }, DisplayMenuState("Games", api), actions) }
        }
    }

    private fun openMenu() {
        rule.onNodeWithTag("menu-handle").performClick()
        rule.onNodeWithTag("menu-panel").assertExists()
    }

    @Test
    fun theHandleOpensItAndTheScrimClosesIt() {
        show()
        rule.onNodeWithTag("menu-panel").assertDoesNotExist()
        openMenu()
        rule.onNodeWithText("Games").assertExists()
        rule.onNodeWithText("Android 5.1").assertExists()
        // The handle hides while the menu is open.
        rule.onNodeWithTag("menu-handle").assertDoesNotExist()
        // Beside the panel, which covers the scrim's middle.
        rule.onNodeWithTag("menu-scrim").performTouchInput { click(Offset(width - 10f, height / 2f)) }
        rule.onNodeWithTag("menu-panel").assertDoesNotExist()
        rule.onNodeWithTag("menu-handle").assertExists()
        assertEquals(emptyList<String>(), calls)
    }

    @Test
    fun eachItemDoesItsThingAndCloses() {
        show()
        val items = listOf(
            "key-Back" to "key ${GuestKeys.BACK}",
            "key-Home" to "key ${GuestKeys.HOME}",
            "key-Recent apps" to "key ${GuestKeys.APP_SWITCH}",
            "menu-Install app…" to "install",
            "menu-Take screenshot" to "screenshot",
            "menu-Stats" to "stats",
            "menu-Settings" to "settings",
            "menu-Back to Nestbox" to "back",
        )
        for ((tag, call) in items) {
            openMenu()
            rule.onNodeWithTag(tag).performClick()
            rule.onNodeWithTag("menu-panel").assertDoesNotExist()
            assertEquals(call, calls.last())
        }
        assertEquals(items.size, calls.size)
    }

    @Test
    fun stoppingAsksFirst() {
        show()
        openMenu()
        rule.onNodeWithTag("menu-Stop virtual phone").performClick()
        rule.onNodeWithText("Stop Games?").assertExists()
        rule.onNodeWithText("Cancel").performClick()
        assertEquals(emptyList<String>(), calls)
        rule.onNodeWithTag("menu-Stop virtual phone").performClick()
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
        rule.onNodeWithTag("key-Home").assertExists()
        rule.onNodeWithTag("key-Recent apps").assertDoesNotExist()
    }
}
