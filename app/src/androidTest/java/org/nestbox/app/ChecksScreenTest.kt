package org.nestbox.app

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasScrollAction
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToNode
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.nestbox.app.DeviceChecks.Id
import org.nestbox.app.DeviceChecks.Phantom
import org.nestbox.app.DeviceChecks.State

/**
 * Card K6: the phone check against made-up phones. Each check is shown
 * passing and failing, and its fix reaches [ChecksActions].
 */
@RunWith(AndroidJUnit4::class)
class ChecksScreenTest {
    @get:Rule
    val rule = createComposeRule()

    private val calls = ArrayList<String>()

    private val actions = object : ChecksActions {
        override fun shell(check: Id, via: Via, fix: Boolean) { calls += "shell $check $via fix=$fix" }
        override fun copyCommands(text: String) { calls += "copy $text" }
        override fun requestBatteryExemption() { calls += "battery" }
        override fun recheck() { calls += "recheck" }
        override fun done() { calls += "done" }
        override fun startPairing() { calls += "startPairing" }
        override fun openWirelessSettings() { calls += "openWirelessSettings" }
        override fun submitPairingCode(code: String) { calls += "code $code" }
        override fun cancelPairing() { calls += "cancelPairing" }
    }

    private val good = DeviceChecks.Facts(
        abis = listOf("arm64-v8a", "armeabi-v7a"),
        pageSize = 4096,
        freeBytes = 80L shl 30,
        sdk = 37,
        phantom = Phantom(read = true, limit = Int.MAX_VALUE),
        batteryExempt = true,
    )

    private fun show(facts: DeviceChecks.Facts, root: Boolean = false, shizuku: ShizukuShell.State = ShizukuShell.State.NOT_INSTALLED) {
        val state = ChecksState(DeviceChecks.evaluate(facts), root, shizuku)
        rule.setContent { MaterialTheme { ChecksScreen(state, actions) } }
    }

    private fun card(id: Id) = hasAnyAncestor(hasTestTag("check-${id.name}"))

    private fun assertState(id: Id, state: State) {
        rule.onNode(hasScrollAction()).performScrollToNode(hasTestTag("check-${id.name}"))
        val label = InstrumentationRegistry.getInstrumentation().targetContext.getString(stateLabel(state))
        rule.onNode(hasText(label) and card(id)).assertExists()
    }

    @Test
    fun everythingPasses() {
        show(good)
        rule.onNodeWithTag("checks-summary").assertTextContains("This phone can run virtual phones.")
        for (id in Id.entries) assertState(id, State.PASS)
        rule.onNodeWithText("Continue").assertDoesNotExist()
        rule.onNodeWithText("Done").performClick()
        assertEquals(listOf("done"), calls)
    }

    @Test
    fun abiFails() {
        show(good.copy(abis = listOf("x86_64", "x86")))
        assertState(Id.ABI, State.FAIL)
        rule.onNode(hasText("This phone offers x86_64, x86. Nestbox needs arm64-v8a.") and card(Id.ABI)).assertExists()
        rule.onNodeWithTag("checks-summary").assertTextContains("the problem below is fixed", substring = true)
    }

    @Test
    fun pageSizeFails() {
        show(good.copy(pageSize = 16384))
        assertState(Id.PAGE_SIZE, State.FAIL)
        rule.onNode(hasText("16 KB", substring = true) and card(Id.PAGE_SIZE)).assertExists()
    }

    @Test
    fun freeSpaceFails() {
        show(good.copy(freeBytes = 300L shl 20))
        assertState(Id.FREE_SPACE, State.FAIL)
        rule.onNode(hasText("300 MB free", substring = true) and card(Id.FREE_SPACE)).assertExists()
    }

    @Test
    fun freeSpaceWarns() {
        show(good.copy(freeBytes = 3L shl 30))
        assertState(Id.FREE_SPACE, State.WARN)
        // A warning does not stop anything.
        rule.onNodeWithTag("checks-summary").assertTextContains("This phone can run virtual phones.")
    }

    @Test
    fun phantomLimitFailsAndIsFixedWithRoot() {
        show(good.copy(phantom = Phantom(read = true, limit = 32)), root = true)
        assertState(Id.PHANTOM, State.FAIL)
        rule.onNode(hasText("Fix with root") and card(Id.PHANTOM)).performClick()
        rule.onNode(hasText("Fix with Shizuku") and card(Id.PHANTOM)).assertDoesNotExist()
        assertEquals(listOf("shell PHANTOM ROOT fix=true"), calls)
    }

    @Test
    fun phantomLimitUnknownIsReadWithShizuku() {
        show(good.copy(phantom = Phantom(read = false)), shizuku = ShizukuShell.State.NO_PERMISSION)
        assertState(Id.PHANTOM, State.UNKNOWN)
        rule.onNode(hasText("Check with root") and card(Id.PHANTOM)).assertDoesNotExist()
        rule.onNode(hasText("Check with Shizuku") and card(Id.PHANTOM)).performClick()
        assertEquals(listOf("shell PHANTOM SHIZUKU fix=false"), calls)
    }

    @Test
    fun phantomLimitWithoutRootShowsAdbCommands() {
        show(good.copy(phantom = Phantom(read = true, limit = 32)))
        assertState(Id.PHANTOM, State.FAIL)
        rule.onNode(hasText("Without root or Shizuku", substring = true) and card(Id.PHANTOM)).assertExists()
        val adb = DeviceChecks.phantomCommands(37).joinToString("\n") { "adb shell $it" }
        rule.onNodeWithTag("adb-PHANTOM").assertTextContains(adb)
        rule.onNode(hasText("Copy commands") and card(Id.PHANTOM)).performClick()
        assertEquals(listOf("copy $adb"), calls)
    }

    @Test
    fun phantomLimitOffersWirelessDebugging() {
        show(good.copy(phantom = Phantom(read = true, limit = 32)))
        assertState(Id.PHANTOM, State.FAIL)
        rule.onNode(hasText("Fix with Wireless debugging") and card(Id.PHANTOM)).performClick()
        assertEquals(listOf("startPairing"), calls)
    }

    @Test
    fun wirelessDebuggingDialogExplainsShellAccess() {
        val state = ChecksState(
            DeviceChecks.evaluate(good.copy(phantom = Phantom(read = true, limit = 32))),
            pairing = true,
        )
        rule.setContent { MaterialTheme { ChecksScreen(state, actions) } }
        rule.onNodeWithText("shell access", substring = true).assertExists()
        rule.onNodeWithText("Open Wireless debugging").performClick()
        assertEquals(listOf("openWirelessSettings"), calls)
    }

    @Test
    fun batteryWarnsAndAsks() {
        show(good.copy(batteryExempt = false))
        assertState(Id.BATTERY, State.WARN)
        rule.onNode(hasText("Allow…") and card(Id.BATTERY)).performClick()
        assertEquals(listOf("battery"), calls)
    }
}
