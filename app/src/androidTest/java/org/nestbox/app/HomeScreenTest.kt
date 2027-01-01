package org.nestbox.app

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.assertTextEquals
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
import androidx.test.platform.app.InstrumentationRegistry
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
        override fun stop(containerId: String) { calls += "stop $containerId" }
        override fun open(containerId: String) { calls += "open $containerId" }
        override fun installApp(containerId: String) { calls += "installApp $containerId" }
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
        override fun showUpdate() { calls += "showUpdate" }
        override fun setChecksOnOpen(on: Boolean) { calls += "setChecksOnOpen $on" }
        override fun updateApp(apk: Updates.Apk) { calls += "updateApp ${apk.url}" }
        override fun cancelAppUpdate() { calls += "cancelAppUpdate" }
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

    private fun systemsTab() = rule.onNodeWithTag("tab-systems").performClick()

    private fun appMenu(item: String) {
        rule.onNodeWithTag("app-menu").performClick()
        rule.onNodeWithText(item).performClick()
    }

    @Test
    fun listsPhonesAndRoms() {
        show(HomeState(containers, mapOf("work" to (634L shl 20)), roms))
        rule.onNodeWithText("Main").assertExists()
        rule.onNodeWithTag("container-work-details").assertTextEquals("Android 7.1 · 1080 × 1920 · 634 MB")
        rule.onNode(hasText("Stopped") and hasAnyAncestor(hasTestTag("container-work"))).assertExists()
        systemsTab()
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
        systemsTab()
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
        systemsTab()
        scrollTo("Nestbox 9")
        val translated = InstrumentationRegistry.getInstrumentation().targetContext.getString(R.string.rom_translated_32bit)
        rule.onNodeWithTag("rom-nbox-32bit").assertTextEquals(translated)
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
        systemsTab()
        rule.onNodeWithTag("rom-nbox-32bit").assertDoesNotExist()
    }

    @Test
    fun startsAndDeletesAStoppedPhone() {
        show(HomeState(containers, emptyMap(), roms))
        rule.onNode(hasText("Start") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        // Delete is in the card's menu.
        rule.onNodeWithTag("menu-work").performClick()
        rule.onNodeWithText("Delete").performClick()
        rule.onNodeWithText("Delete Work phone?").assertExists()
        rule.onNodeWithText("Cancel").performClick()
        rule.onNodeWithTag("menu-work").performClick()
        rule.onNodeWithText("Delete").performClick()
        rule.onNodeWithTag("confirm-delete").performClick()
        assertEquals(listOf("start work", "delete work"), calls)
    }

    @Test
    fun aRunningPhoneOffersOpenAndStopAndOthersStillStart() {
        val running = VmStateMachine.Status(VmState.RUNNING, "work", true, null, 720, 1280)
        show(HomeState(containers, emptyMap(), roms, statuses = listOf(running, VmStateMachine.Status())))
        rule.onNode(hasText("Open") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        rule.onNodeWithTag("menu-work").performClick()
        // A running phone cannot be deleted.
        rule.onNodeWithText("Delete").assertDoesNotExist()
        rule.onNodeWithText("Install app…").performClick()
        rule.onNode(hasText("Stop") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        // Several phones run at once (card P5).
        rule.onNode(hasText("Start") and hasAnyAncestor(hasTestTag("container-main"))).performClick()
        assertEquals(listOf("open work", "installApp work", "stop work", "start main"), calls)
    }

    @Test
    fun twoRunningPhonesEachHaveTheirOwnButtons() {
        val work = VmStateMachine.Status(VmState.RUNNING, "work", true, null, 720, 1280)
        val main = VmStateMachine.Status(VmState.STARTING, "main", false, null, 720, 1280)
        // A failed start shows on its own card; the slot it ran in is free again.
        val failed = VmStateMachine.Status(VmState.STOPPED, "other", error = "It broke.")
        val all = containers + Library.Container("other", "Other phone", null, 3)
        show(HomeState(all, emptyMap(), roms, statuses = listOf(main, work, failed)))
        rule.onNodeWithTag("group-Running").assertExists()
        rule.onNode(hasText("Starting…") and hasAnyAncestor(hasTestTag("container-main"))).assertExists()
        rule.onNode(hasText("Running") and hasAnyAncestor(hasTestTag("container-work"))).assertExists()
        rule.onNodeWithTag("container-other-error").assertExists()
        rule.onNode(hasText("Stop") and hasAnyAncestor(hasTestTag("container-main"))).performClick()
        rule.onNode(hasText("Open") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        rule.onNode(hasText("Stop") and hasAnyAncestor(hasTestTag("container-work"))).performClick()
        assertEquals(listOf("stop main", "open work", "stop work"), calls)
    }

    @Test
    fun cardsShowTheLiveScreenOrTheLastOne() {
        val running = VmStateMachine.Status(VmState.RUNNING, "work", true, null, 720, 1280)
        val stopped = VmStateMachine.Status(VmState.STOPPED, "work", true, null, 720, 1280)
        var state by mutableStateOf(HomeState(containers, emptyMap(), roms, statuses = listOf(running), lastScreens = setOf("work")))
        rule.setContent {
            MaterialTheme {
                HomeScreen(
                    state, actions,
                    preview = { androidx.compose.foundation.layout.Box(Modifier.testTag("preview")) },
                    lastScreen = { id -> androidx.compose.foundation.layout.Box(Modifier.testTag("last-$id")) },
                )
            }
        }
        // Running: the live screen, not the last one.
        rule.onNodeWithTag("preview").assertExists()
        rule.onNodeWithTag("last-work").assertDoesNotExist()
        // Stopped: the last one.
        state = state.copy(statuses = listOf(stopped))
        rule.onNodeWithTag("preview").assertDoesNotExist()
        rule.onNodeWithTag("last-work").assertExists()
        // Never seen: neither.
        rule.onNodeWithTag("last-main").assertDoesNotExist()
    }

    @Test
    fun createsFromTheChosenRom() {
        show(HomeState(containers, emptyMap(), roms))
        rule.onNodeWithTag("new-phone").performClick()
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
        rule.onNodeWithTag("new-phone").performClick()
        rule.onNodeWithText("This phone's screen: 1080 × 2400, 396 dpi (recommended)").performScrollTo().assertExists()
        rule.onNodeWithText("Create").performClick()
        assertEquals(listOf("create aosp-7-1  1080x2400@396"), calls)
    }

    @Test
    fun withoutThePhonesScreenTheDefault() {
        show(HomeState(containers, emptyMap(), roms, hostScreen = null))
        rule.onNodeWithTag("new-phone").performClick()
        rule.onNodeWithText("Create").performClick()
        assertEquals(listOf("create aosp-7-1  720x1280@320"), calls)
    }

    @Test
    fun noRomNoCreating() {
        show(HomeState(emptyList(), emptyMap(), emptyList()))
        rule.onNodeWithText("No virtual phones yet").assertExists()
        rule.onNodeWithTag("new-phone").assertDoesNotExist()
        // The empty list leads to the systems.
        rule.onNodeWithText("Get a system").performClick()
        scrollTo("Import ROM…")
        rule.onNodeWithText("Import ROM…").assertIsEnabled().performClick()
        rule.onNodeWithText("Download ROM…").performClick()
        // It starts as the latest release's ROM.
        rule.onNodeWithTag("rom-url").assertTextContains(Updates.ROM_URL)
        rule.onNodeWithTag("rom-url").performTextReplacement("https://example.org/a.nbrom")
        rule.onNodeWithTag("rom-url-download").performClick()
        assertEquals(listOf("importFile", "importUrl https://example.org/a.nbrom"), calls)
    }

    @Test
    fun updates() {
        var state by mutableStateOf(HomeState(containers, emptyMap(), roms))
        rule.setContent { MaterialTheme { HomeScreen(state, actions) } }
        appMenu("Check for updates")
        assertEquals(listOf("checkUpdates"), calls)

        val release = Updates.Release("0.2.0", "https://example.org/r")
        val old = Library.Rom("nbox-9-arm64", "Android 9 (Nestbox)", 28, verified = true, bytes = 1, buildVersion = "2026.11.27")
        val current = Library.Rom(Updates.ROM_ID, "Android 7.1.2 (Nestbox)", 25, verified = true, bytes = 1, buildVersion = "2026.12.01")
        val builds = mapOf(old.id to "2026.12.01", current.id to "2026.12.01")
        state = state.copy(
            roms = listOf(old, current),
            update = Updates.Result.Found(release, true, builds),
            romCheck = Updates.RomCheck(builds, 1),
        )
        rule.onNodeWithText("Nestbox 0.2.0 is available.").assertExists()
        rule.onNodeWithText("Newer builds of installed systems:\n• Android 9 (Nestbox)").assertExists()
        rule.onNodeWithText("Release page").performClick()
        rule.onNodeWithText("Show systems").performClick()
        assertEquals(listOf("checkUpdates", "openPage https://example.org/r", "dismissUpdate"), calls)

        // The Systems tab offers it for the older one only.
        calls.clear()
        state = state.copy(update = null)
        rule.onNodeWithText("1 update available.").assertExists()
        rule.onNodeWithTag("update-rom-${current.id}").assertDoesNotExist()
        rule.onNodeWithTag("update-rom-${old.id}").performClick()
        rule.onNodeWithTag("check-roms").performClick()
        assertEquals(
            listOf("importUrl https://github.com/${Updates.REPO}/releases/latest/download/${old.id}.nbrom", "checkUpdates"),
            calls,
        )
        // It is shown while it downloads, and gone once the later build is in.
        state = state.copy(job = VmClient.Job(VmJobs.IMPORT_ROM, VmJobs.RUNNING, done = 50, total = 100))
        rule.onNodeWithText("Updating…").assertExists()
        // The progress is in sight wherever the list is.
        rule.onNodeWithText("50 %").assertIsDisplayed()
        scrollTo("Import ROM…")
        rule.onNodeWithText("50 %").assertIsDisplayed()
        scrollTo("Check for updates")
        state = state.copy(job = VmClient.Job(), roms = listOf(old.copy(buildVersion = "2026.12.01"), current))
        rule.onNodeWithTag("update-rom-${old.id}").assertDoesNotExist()
        rule.onNodeWithText("No updates found on", substring = true).assertExists()

        // The app's own update.
        calls.clear()
        val apk = Updates.Apk("https://example.org/a.apk", 100L shl 20, "")
        state = state.copy(update = Updates.Result.Found(release.copy(apk = apk), true), statuses = emptyList())
        rule.onNodeWithTag("update-app").performClick()
        state = state.copy(appUpdate = AppUpdate.State.Downloading(30L shl 20, 100L shl 20))
        rule.onNodeWithText("Downloading: 30 MB of 100 MB").assertExists()
        rule.onNodeWithTag("update-app").assertDoesNotExist()
        rule.onNodeWithText("Close").assertDoesNotExist()
        rule.onNodeWithText("Cancel").performClick()
        state = state.copy(appUpdate = AppUpdate.State.Failed(Updates.Reason.Text("no network")))
        rule.onNodeWithText("Not updated: no network").assertExists()
        rule.onNodeWithTag("update-app").performClick()
        assertEquals(listOf("updateApp ${apk.url}", "cancelAppUpdate", "updateApp ${apk.url}"), calls)
        state = state.copy(appUpdate = AppUpdate.State.Idle)

        calls.clear()
        state = state.copy(update = Updates.Result.NoRelease)
        rule.onNodeWithText("No release has been published yet.").assertExists()
        rule.onNodeWithText("Release page").assertDoesNotExist()
        rule.onNodeWithText("Close").performClick()
        assertEquals(listOf("dismissUpdate"), calls)
    }

    @Test
    fun aNewerAppFoundAtTheStart() {
        val found = Updates.Result.Found(Updates.Release("0.2.0", "https://example.org/r"), true)
        show(HomeState(containers, emptyMap(), roms, appUpdateFound = found))
        rule.onNode(hasText("Update") and hasAnyAncestor(hasTestTag("app-update"))).performClick()
        appMenu("Check when Nestbox opens")
        assertEquals(listOf("showUpdate", "setChecksOnOpen false"), calls)
    }

    @Test
    fun aCheckProblemIsShown() {
        show(HomeState(containers, emptyMap(), roms, checkProblem = "Memory page size: 16 KB."))
        rule.onNodeWithText("Memory page size: 16 KB.").assertExists()
        rule.onNode(hasText("Fix…") and hasAnyAncestor(hasTestTag("check-problem"))).performClick()
        appMenu("Phone check")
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
        // No new phone, no other import.
        rule.onNodeWithTag("new-phone").assertDoesNotExist()
        systemsTab()
        scrollTo("Import ROM…")
        rule.onNodeWithText("Import ROM…").assertIsNotEnabled()
        // Its end is shown until read.
        state = state.copy(job = VmClient.Job(VmJobs.IMPORT_ROM, VmJobs.DONE, message = "Imported Custom build."))
        rule.onNodeWithText("Imported Custom build.").assertIsDisplayed()
        rule.onNodeWithText("OK").performClick()
        assertEquals(listOf("confirmUnsigned", "dismissJob"), calls)
    }

    @Test
    fun systemsAreDownloadedFromTheCatalog() {
        val installed = Library.Rom(Updates.ROM_ID, "Android 7.1.2 (Nestbox)", 25, verified = true, bytes = 1)
        show(HomeState(containers, emptyMap(), roms + installed))
        systemsTab()
        // Installed: no button.
        scrollTo("Android 7.1 Nougat")
        rule.onNode(hasText("Installed") and hasAnyAncestor(hasTestTag("catalog-${Updates.ROM_ID}"))).assertExists()
        rule.onNode(hasText("Get") and hasAnyAncestor(hasTestTag("catalog-${Updates.ROM_ID}"))).assertDoesNotExist()
        scrollTo("Android 13")
        rule.onNode(hasText("Get") and hasAnyAncestor(hasTestTag("catalog-nbox-13-arm64"))).performClick()
        assertEquals(listOf("importUrl https://github.com/${Updates.REPO}/releases/latest/download/nbox-13-arm64.nbrom"), calls)
    }

    @Test
    fun aboutShowsTheVersion() {
        show(HomeState(containers, emptyMap(), roms, appVersion = "0.3.0"))
        appMenu("About Nestbox")
        rule.onNodeWithText("Nestbox 0.3.0").assertExists()
        rule.onNodeWithText("Project page").performClick()
        assertEquals(listOf("openPage $PROJECT_PAGE"), calls)
    }

    @Test
    fun languageMenuShowsTheLanguageDialog() {
        show(HomeState(containers, emptyMap(), roms))
        appMenu("Language")
        rule.onNodeWithText("App language").assertExists()
        rule.onNodeWithText("Follow system").assertExists()
        rule.onNodeWithText("简体中文").assertExists()
        rule.onNodeWithText("English").assertExists()
        rule.onNodeWithText("OK").performClick()
        rule.onNodeWithText("App language").assertDoesNotExist()
    }

    @Test
    fun theRunningPhoneIsGroupedFirstWithItsStats() {
        val running = VmStateMachine.Status(VmState.RUNNING, "work", true, null, 720, 1280)
        rule.setContent {
            MaterialTheme {
                HomeScreen(
                    HomeState(containers, emptyMap(), roms, statuses = listOf(running)),
                    actions,
                    // A dialog, as the real one, in its own window.
                    stats = { c, dismiss ->
                        androidx.compose.material3.AlertDialog(
                            onDismissRequest = dismiss,
                            confirmButton = {
                                androidx.compose.material3.TextButton(onClick = dismiss, modifier = Modifier.testTag("stats-of-${c.id}")) {
                                    androidx.compose.material3.Text("close stats")
                                }
                            },
                        )
                    },
                )
            }
        }
        rule.onNodeWithTag("group-Running").assertExists()
        rule.onNodeWithTag("group-Not running").assertExists()
        // Only a running phone has stats.
        rule.onNodeWithTag("stats-main").assertDoesNotExist()
        rule.onNodeWithTag("stats-work").performClick()
        rule.onNodeWithTag("stats-of-work").assertExists().performClick()
        rule.onNodeWithTag("stats-of-work").assertDoesNotExist()
    }

    @Test
    fun noGroupsWhileNothingRuns() {
        show(HomeState(containers, emptyMap(), roms))
        rule.onNodeWithTag("group-Running").assertDoesNotExist()
        rule.onNodeWithTag("group-Not running").assertDoesNotExist()
    }
}
