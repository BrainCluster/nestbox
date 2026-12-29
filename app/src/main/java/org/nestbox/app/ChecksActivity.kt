package org.nestbox.app

import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.launch
import org.nestbox.app.adb.PairState
import org.nestbox.app.adb.PairingService
import org.nestbox.app.adb.ProcessLimit
import kotlin.concurrent.thread

/**
 * The phone check (card K6). Opens by itself on the app's first start, and
 * from the home screen afterwards. Root and Shizuku are used only when the
 * user taps their buttons.
 */
class ChecksActivity : ComponentActivity() {
    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(AppLanguageStore.wrap(newBase))
    }

    companion object {
        const val EXTRA_FIRST_RUN = "firstRun"
    }

    private var state by mutableStateOf(ChecksState())
    /** True while we are opening Settings ourselves, so onStop is not "leaving the flow". */
    private var openingSettings = false

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        state = state.copy(firstRun = intent.getBooleanExtra(EXTRA_FIRST_RUN, false))
        setContent {
            NestboxTheme {
                Surface(modifier = Modifier.fillMaxSize()) {
                    ChecksScreen(state, actions)
                }
            }
        }
        lifecycleScope.launch {
            ProcessLimit.state.collect { pair ->
                state = state.copy(pair = pair)
                if (pair is PairState.Done) {
                    state = state.copy(message = getString(R.string.checks_limit_lifted))
                    recheck()
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        openingSettings = false
        // Also after the battery dialog or Shizuku's own screen.
        recheck()
    }

    override fun onStop() {
        super.onStop()
        // Leaving the phone check (not going to Wireless debugging) ends the pairing flow.
        if (state.pairing && !openingSettings) stopPairing()
    }

    override fun onDestroy() {
        if (state.pairing) stopPairing()
        super.onDestroy()
    }

    private fun recheck() {
        thread(name = "nb-checks") {
            val checks = DeviceChecks.evaluate(DeviceProbe.facts(this))
            val root = RootShell.available()
            val shizuku = ShizukuShell.state(this)
            runOnUiThread { state = state.copy(checks = checks, root = root, shizuku = shizuku) }
        }
    }

    private val actions = object : ChecksActions {
        override fun shell(check: DeviceChecks.Id, via: Via, fix: Boolean) {
            if (via == Via.SHIZUKU) {
                when (ShizukuShell.state(this@ChecksActivity)) {
                    ShizukuShell.State.NOT_INSTALLED -> return
                    ShizukuShell.State.NOT_RUNNING -> {
                        state = state.copy(message = getString(R.string.checks_shizuku_not_running))
                        packageManager.getLaunchIntentForPackage(ShizukuShell.PACKAGE)?.let { startActivity(it) }
                        return
                    }
                    ShizukuShell.State.NO_PERMISSION -> {
                        ShizukuShell.requestPermission { granted ->
                            if (granted) shell(check, via, fix)
                            else state = state.copy(message = getString(R.string.checks_shizuku_no_permission))
                        }
                        return
                    }
                    ShizukuShell.State.READY -> {}
                }
            }
            state = state.copy(busy = true, message = null)
            thread(name = "nb-checks-shell") {
                val message = runShell(via, fix)
                val checks = DeviceChecks.evaluate(DeviceProbe.facts(this@ChecksActivity))
                runOnUiThread { state = state.copy(busy = false, message = message, checks = checks) }
            }
        }

        override fun copyCommands(text: String) {
            getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("adb commands", text))
            Toast.makeText(this@ChecksActivity, getString(R.string.checks_copied), Toast.LENGTH_SHORT).show()
        }

        override fun startPairing() {
            if (ProcessLimit.state.value !is PairState.Working) ProcessLimit.reset()
            state = state.copy(pairing = true, pair = ProcessLimit.state.value)
            PairingService.start(this@ChecksActivity)
        }

        override fun openWirelessSettings() {
            // Developer options, pointed at the Wireless debugging switch: these
            // are the standard Settings extras for highlighting a row.
            val key = "toggle_adb_wireless"
            val wireless = Intent(Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS)
                .putExtra(":settings:fragment_args_key", key)
                .putExtra(":settings:show_fragment_args", android.os.Bundle().apply { putString(":settings:fragment_args_key", key) })
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            openingSettings = true
            try {
                startActivity(wireless)
            } catch (_: Exception) {
                try {
                    startActivity(Intent(Settings.ACTION_DEVICE_INFO_SETTINGS))
                } catch (_: Exception) {
                    openingSettings = false
                }
            }
        }

        override fun submitPairingCode(code: String) {
            ProcessLimit.start(this@ChecksActivity, code)
        }

        override fun cancelPairing() = stopPairing()

        @SuppressLint("BatteryLife") // The guest is a long-running service the user started.
        override fun requestBatteryExemption() {
            val ask = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName"))
            try {
                startActivity(ask)
            } catch (_: Exception) {
                startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
            }
        }

        override fun recheck() = this@ChecksActivity.recheck()

        override fun done() {
            DeviceProbe.markSeen(this@ChecksActivity)
            finish()
        }
    }

    private fun stopPairing() {
        PairingService.stop(this)
        ProcessLimit.reset()
        state = state.copy(pairing = false, pair = PairState.Idle)
    }

    /** Off the main thread. What to tell the user. */
    private fun runShell(via: Via, fix: Boolean): String {
        val shell: PrivilegedShell = when (via) {
            Via.ROOT -> RootShell
            Via.SHIZUKU -> {
                if (!ShizukuShell.connect(this)) return getString(R.string.checks_shizuku_no_helper)
                ShizukuShell
            }
        }
        try {
            if (fix) {
                for (cmd in DeviceChecks.phantomCommands(android.os.Build.VERSION.SDK_INT)) {
                    val r = shell.run(cmd)
                    if (r.exit != 0) {
                        return getString(R.string.checks_command_failed, cmd, r.exit, r.output.trim().take(200))
                    }
                }
            }
            val p = DeviceProbe.readPrivileged(this, shell)
            return when {
                !p.read -> getString(
                    if (via == Via.ROOT) R.string.checks_root_not_granted else R.string.checks_setting_not_read,
                )
                fix -> getString(R.string.checks_limit_lifted)
                else -> getString(R.string.checks_read)
            }
        } catch (e: Exception) {
            return getString(R.string.checks_did_not_work, e.message)
        } finally {
            if (via == Via.SHIZUKU) ShizukuShell.disconnect()
        }
    }
}
