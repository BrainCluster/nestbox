package org.nestbox.app

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.hasScrollAction
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Cards K4 and K5: the home screen against a fake library (no service, no
 * files). Each action the user takes must reach [HomeActions] with the
 * right arguments.
 */
@RunWith(AndroidJUnit4::class)
class HomeScreenTest {
    @get:Rule
    val rule = createComposeRule()

    private val calls = ArrayList<String>()

    private val actions = object : HomeActions {
        override fun start(containerId: String) { calls += "start $containerId" }
        override fun stop() { calls += "stop" }
        override fun open() { calls += "open" }
        override fun installApp() { calls += "installApp" }
        override fun create(romId: String, name: String, screen: Library.Screen) {
            calls += "create $romId $name ${screen.arg}"
        }
        override fun delete(containerId: String) { calls += "delete $containerId" }
        override fun importFile() { calls += "importFile" }
        override fun importUrl(url: String) { calls += "importUrl $url" }
        override fun deleteRom(romId: String) { calls += "deleteRom $romId" }
        override fun confirmUnsigned() { calls += "confirmUnsigned" }
        override fun dismissJob() { calls += "dismissJob" }
        override fun openChecks() { calls += "openChecks" }
        override fun openSettings(containerId: String) { calls += "openSettings $containerId" }
        override fun openLicences() { calls += "openLicences" }
        override fun checkUpdates() { calls += "checkUpdates" }
        override fun dismissUpdate() { calls += "dismissUpdate" }
        override fun openPage(url: String) { calls += "openPage $url" }
    }

    private val roms = listOf(
        Library.Rom("aosp-7-1", "Android 7.1", 25, verified = true, bytes = 250L shl 20),
        Library.Rom("custom", "Custom build", 25, verified = false, bytes = 300L shl 20),
    )
    private val containers = listOf(
        Library.Container("main", "Main", null, 1),
        Library.Container("work", "Work phone", "aosp-7-1", 2, screen = Library.Screen(1080, 1920, 420)),
    )

    private fun show(state: HomeState) {
        rule.setContent { MaterialTheme { HomeScreen(state, actions) } }
    }

    private fun scrollTo(text: String) {
        rule.onNode(hasScrollAction()).performScrollToNode(hasText(text))
    }

    @Test
    fun listsPhonesAndRoms() {
        show(HomeState(containers, mapOf("work" to (634L shl 20)), roms))
        rule.onNodeWithText("Main").assertExists()
        rule.onNodeWithText("Stopped · Android 7.1 · 1080 × 1920 · 634 MB").assertExists()
        scrollTo("Custom build")
        rule.onNodeWithText("Android 7.1 · API 25 · unverified · 300 MB").assertExists()
    }

    @Test
    fun warnsAbout32BitRomsOnA64BitOnlyPhone() {
        val mixed = Library.Rom("nbox", "Nestbox 9", 28, verified = true, bytes = 1, abis = listOf("arm64-v8a", "armeabi-v7a"))
        val phones = listOf(Library.Container("old", "Old phone", "nbox", 1, needs32Bit = true))
        show(HomeState(phones, emptyMap(), roms + mixed, host32Bit = false))
        rule.onNodeWithText("Its system needs 32-bit support, which this phone does not have: it cannot start.")
            .assertExists()
        rule.onNode(hasText("Start") and hasAnyAncestor(hasTestTag("container-old"))).assertIsNotEnabled()
        scrollTo("Nestbox 9")
        rule.onNodeWithTag("rom-nbox-32bit").assertExists()
        // 64-bit-only ROMs get no warning.
        rule.onNodeWithTag("rom-aosp-7-1-32bit").assertDoesNotExist()
        assertEquals(emptyList<String>(), calls)
    }

    @Test
    fun a64BitOnlyPhoneWithTheTranslatorStarts32BitSystems() {
        val mixed = Library.Rom("nbox", "Nestbox 9", 28, verified = true, bytes = 1, abis = listOf("arm64-v8a", "armeabi-v7a"))
        val phones = listOf(
            Library.Container("old", "Old phone", "nbox", 1, needs32Bit = true),
            Library.Container("new", "New phone", "aosp-7-1", 2),
        )
        show(HomeState(phones, emptyMap(), roms + mixed, host32Bit = false, canTranslate32 = true))
        rule.onNodeWithText("Its system needs 32-bit support, which this phone does not have: it cannot start.")
            .assertDoesNotExist()
        rule.onNode(hasText("Start") and hasAnyAncestor(hasTestTag("container-old"))).assertIsEnabled()
        rule.onNodeWithTag("container-old-translated").assertExists()
        rule.onNodeWithTag("container-new-translated").assertDoesNotExist()
        rule.onNode(hasText("Start") and hasAnyAncestor(hasTestTag("container-old"))).performClick()
        assertEquals(listOf("start old"), calls)
        scrollTo("Nestbox 9")
        rule.onNodeWithText(Library.TRANSLATED_32_BIT).assertExists()
        rule.onNodeWithTag("rom-aosp-7-1-32bit").assertDoesNotExist()
    }

    @Test
    fun forcedTranslationIsNotedWhereThePhoneRuns32BitCode() {
        val phones = listOf(
            Library.Container("old", "Old phone", "nbox", 1, Library.Settings(translate32 = true), needs32Bit = true),
            Library.Container("other", "Other phone", "nbox", 2, needs32Bit = true),
        )
        show(HomeState(phones, emptyMap(), roms, host32Bit = true, canTranslate32 = true))
        rule.onNodeWithTag("container-old-translated").assertExists()
        rule.onNodeWithTag("container-other-translated").assertDoesNotExist()
    }

    @Test
    fun noWarningWhereThePhoneRuns32BitCode() {
        val mixed = Library.Rom("nbox", "Nestbox 9", 28, verified = true, bytes = 1, abis = listOf("arm64-v8a", "armeabi-v7a"))
        val phones = listOf(Library.Container("old", "Old phone", "nbox", 1, needs32Bit = true))
        show(HomeState(phones, emptyMap(), roms + mixed, host32Bit = true))
        rule.onNode(hasText("Start") and hasAnyAncestor(hasTestTag("container-old"))).assertIsEnabled()
        rule.onNodeWithTag("rom-nbox-32bit").assertDoesNotExist()
    }

    @Test
    fun startsAndDeletesAStoppedPhone() {
        show(HomeState(containers, emptyMap(), roms))
        rule.onNode(hasText("Start") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        rule.onNode(hasText("Delete") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        rule.onNodeWithText("Delete Work phone?").assertExists()
        rule.onNodeWithText("Cancel").performClick()
        rule.onNode(hasText("Delete") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        rule.onNodeWithTag("confirm-delete").performClick()
        assertEquals(listOf("start work", "delete work"), calls)
    }

    @Test
    fun aRunningPhoneOffersOpenAndStopAndBlocksTheOthers() {
        val running = VmStateMachine.Status(VmState.RUNNING, "work", true, null, 720, 1280)
        show(HomeState(containers, emptyMap(), roms, status = running))
        rule.onNode(hasText("Start") and hasAnyAncestor(hasTestTag("container-main"))).assertIsNotEnabled()
        rule.onNode(hasText("Open") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        rule.onNode(hasText("Install app…") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        rule.onNode(hasText("Stop") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        assertEquals(listOf("open", "installApp", "stop"), calls)
    }

    @Test
    fun cardScreensCollapseAndCloseWhenTheGuestStops() {
        val running = VmStateMachine.Status(VmState.RUNNING, "work", true, null, 720, 1280)
        val stopped = VmStateMachine.Status(VmState.STOPPED, "work", true, null, 720, 1280)
        var state by mutableStateOf(HomeState(containers, emptyMap(), roms, status = running, lastScreens = setOf("work")))
        rule.setContent {
            MaterialTheme {
                HomeScreen(
                    state, actions,
                    preview = { androidx.compose.foundation.layout.Box(Modifier.testTag("preview")) },
                    lastScreen = { id -> androidx.compose.foundation.layout.Box(Modifier.testTag("last-$id")) },
                )
            }
        }
        // Running: the preview is open, and can be closed and opened again.
        rule.onNodeWithTag("preview").assertExists()
        rule.onNodeWithTag("screen-toggle-work").performClick()
        rule.onNodeWithTag("preview").assertDoesNotExist()
        rule.onNodeWithTag("screen-toggle-work").performClick()
        rule.onNodeWithTag("preview").assertExists()
        // Stopping closes it; the last screen opens on request.
        state = state.copy(status = stopped)
        rule.onNodeWithTag("preview").assertDoesNotExist()
        rule.onNodeWithTag("last-work").assertDoesNotExist()
        rule.onNodeWithTag("screen-toggle-work").performClick()
        rule.onNodeWithTag("last-work").assertExists()
        // Started again it is open; stopped again, closed, though it was
        // open before it started.
        state = state.copy(status = running)
        rule.onNodeWithTag("preview").assertExists()
        state = state.copy(status = stopped)
        rule.onNodeWithTag("last-work").assertDoesNotExist()
        // Nothing to show, no toggle.
        rule.onNodeWithTag("screen-toggle-main").assertDoesNotExist()
    }

    @Test
    fun createsFromTheChosenRom() {
        show(HomeState(containers, emptyMap(), roms))
        scrollTo("New virtual phone")
        rule.onNodeWithText("New virtual phone").performClick()
        rule.onNodeWithTag("new-name").performTextInput("Games")
        rule.onNodeWithText("Custom build (unverified)").performClick()
        // Card K8: the screen is chosen here; the default is the first.
        rule.onNodeWithTag("screen-1080x1920@420").performScrollTo().performClick()
        rule.onNodeWithText("Create").performClick()
        assertEquals(listOf("create custom Games 1080x1920@420"), calls)
    }

    @Test
    fun thePhonesScreenIsRecommended() {
        // Card K8: when the guest can have the phone's own screen, a new
        // virtual phone gets it unless another is chosen.
        show(HomeState(containers, emptyMap(), roms, hostScreen = Library.Screen(1080, 2400, 396)))
        scrollTo("New virtual phone")
        rule.onNodeWithText("New virtual phone").performClick()
        rule.onNodeWithText("This phone's screen: 1080 × 2400, 396 dpi (recommended)").performScrollTo().assertExists()
        rule.onNodeWithText("Create").performClick()
        assertEquals(listOf("create aosp-7-1  1080x2400@396"), calls)
    }

    @Test
    fun withoutThePhonesScreenTheDefault() {
        show(HomeState(containers, emptyMap(), roms, hostScreen = null))
        scrollTo("New virtual phone")
        rule.onNodeWithText("New virtual phone").performClick()
        rule.onNodeWithText("Create").performClick()
        assertEquals(listOf("create aosp-7-1  720x1280@320"), calls)
    }

    @Test
    fun noRomNoCreating() {
        show(HomeState(emptyList(), emptyMap(), emptyList()))
        rule.onNodeWithText("None yet. Import a ROM below, then create a virtual phone from it.").assertExists()
        rule.onNodeWithText("New virtual phone").assertIsNotEnabled()
        rule.onNodeWithText("Import ROM…").assertIsEnabled().performClick()
        rule.onNodeWithText("Download ROM…").performClick()
        // It starts as the latest release's ROM.
        rule.onNodeWithTag("rom-url").assertTextContains(Updates.ROM_URL)
        rule.onNodeWithTag("rom-url").performTextReplacement("https://example.org/a.nbrom")
        rule.onNodeWithText("Download").performClick()
        assertEquals(listOf("importFile", "importUrl https://example.org/a.nbrom"), calls)
    }

    @Test
    fun updates() {
        var state by mutableStateOf(HomeState(containers, emptyMap(), roms))
        rule.setContent { MaterialTheme { HomeScreen(state, actions) } }
        scrollTo("Check for updates")
        rule.onNodeWithText("Check for updates").performClick()
        assertEquals(listOf("checkUpdates"), calls)

        val release = Updates.Release("0.2.0", "https://example.org/r", "https://example.org/m.json", "https://example.org/r.nbrom")
        state = state.copy(update = Updates.Result.Found(release, true, "2026.12.01", true))
        rule.onNodeWithText("Nestbox 0.2.0 is available.").assertExists()
        rule.onNodeWithText("The release's ROM, build 2026.12.01, is newer than the one installed.").assertExists()
        rule.onNodeWithText("Release page").performClick()
        rule.onNodeWithText("Download ROM").performClick()
        assertEquals(
            listOf("checkUpdates", "openPage https://example.org/r", "dismissUpdate", "importUrl https://example.org/r.nbrom"),
            calls,
        )

        calls.clear()
        state = state.copy(update = Updates.Result.NoRelease)
        rule.onNodeWithText("No release has been published yet.").assertExists()
        rule.onNodeWithText("Release page").assertDoesNotExist()
        rule.onNodeWithText("Close").performClick()
        assertEquals(listOf("dismissUpdate"), calls)
    }

    @Test
    fun aCheckProblemIsShown() {
        show(HomeState(containers, emptyMap(), roms, checkProblem = "Memory page size: 16 KB."))
        rule.onNodeWithText("Memory page size: 16 KB.").assertExists()
        rule.onNode(hasText("Fix…") and hasAnyAncestor(hasTestTag("check-problem"))).performClick()
        scrollTo("Phone check")
        rule.onNodeWithText("Phone check").performClick()
        assertEquals(listOf("openChecks", "openChecks"), calls)
    }

    @Test
    fun unsignedImportAsksFirst() {
        var state by mutableStateOf(
            HomeState(
                roms = roms,
                job = VmClient.Job(VmJobs.IMPORT_ROM, VmJobs.NEEDS_CONFIRMATION, message = "Not signed."),
            ),
        )
        rule.setContent { MaterialTheme { HomeScreen(state, actions) } }
        rule.onNodeWithText("Unsigned ROM").assertExists()
        rule.onNodeWithText("Import anyway").performClick()
        assertEquals(listOf("confirmUnsigned"), calls)
        // While a job runs, nothing else may start.
        state = state.copy(job = VmClient.Job(VmJobs.IMPORT_ROM, VmJobs.RUNNING, done = 50, total = 100))
        rule.onNodeWithText("Importing ROM…").assertExists()
        rule.onNodeWithText("Import ROM…").assertIsNotEnabled()
        // Its end is shown until read.
        state = state.copy(job = VmClient.Job(VmJobs.IMPORT_ROM, VmJobs.DONE, message = "Imported Custom build."))
        rule.onNodeWithText("Imported Custom build.").assertExists()
        rule.onNodeWithText("OK").performClick()
        assertEquals(listOf("confirmUnsigned", "dismissJob"), calls)
    }
}
