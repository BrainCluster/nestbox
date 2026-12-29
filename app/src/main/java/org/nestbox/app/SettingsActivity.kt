package org.nestbox.app

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import kotlin.concurrent.thread

/** One virtual phone's settings (cards K7, K8) and its log export (K7). */
class SettingsActivity : ComponentActivity() {
    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(AppLanguageStore.wrap(newBase))
    }

    companion object {
        const val EXTRA_CONTAINER = "container"
    }

    private lateinit var id: String
    private var state by mutableStateOf<SettingsState?>(null)

    /** A save waiting for the answer to a permission. */
    private var pendingSave: (() -> Unit)? = null

    /** Why the settings being saved lost a permission the user did not give. */
    private var denied: String? = null

    private val askMicrophone = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        pendingSave?.invoke()
        pendingSave = null
    }

    private val askLocation = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        pendingSave?.invoke()
        pendingSave = null
    }

    private val createZip = registerForActivityResult(ActivityResultContracts.CreateDocument("application/zip")) { uri ->
        if (uri != null) export(uri)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        id = intent.getStringExtra(EXTRA_CONTAINER) ?: Vm.DEFAULT_CONTAINER
        setContent {
            NestboxTheme {
                Surface(modifier = Modifier.fillMaxSize()) {
                    state?.let { SettingsScreen(it, actions) }
                }
            }
        }
        reload(null)
    }

    private fun reload(message: String?) {
        thread(name = "nb-settings") {
            val c = Library.containers(filesDir).firstOrNull { it.id == id }
            val running = Vm.isRunning(this, id)
            runOnUiThread {
                if (c == null) {
                    finish()
                } else {
                    state = SettingsState(
                        c, running, message = message, hostScreen = Library.Screen.host(this),
                        host32Bit = Vm.host32Bit, canTranslate32 = Vm.canTranslate32(this),
                    )
                }
            }
        }
    }

    private fun export(uri: Uri) {
        state = state?.copy(exporting = true, message = null)
        thread(name = "nb-log-export") {
            val message = try {
                val out = contentResolver.openOutputStream(uri)
                    ?: throw IllegalStateException(getString(R.string.settings_cannot_open_file))
                val names = LogExport.write(this, id, out)
                getString(R.string.settings_message_export_saved, names.size)
            } catch (e: Exception) {
                getString(R.string.settings_message_not_saved, e.message)
            }
            runOnUiThread { state = state?.copy(exporting = false, message = message) }
        }
    }

    private val actions = object : SettingsActions {
        override fun save(name: String, settings: Library.Settings, screen: Library.Screen) {
            askAndStore(name, settings, screen)
        }

        /**
         * Saves, first asking for the permissions the settings need and this
         * app does not have: the microphone's, and the phone's location for
         * host GPS. A refused permission saves the setting without it.
         */
        private fun askAndStore(name: String, settings: Library.Settings, screen: Library.Screen) {
            if (settings.microphone && !Vm.mayRecord(this@SettingsActivity)) {
                pendingSave = {
                    if (Vm.mayRecord(this@SettingsActivity)) {
                        askAndStore(name, settings, screen)
                    } else {
                        denied = this@SettingsActivity.getString(R.string.settings_message_saved_no_mic)
                        askAndStore(name, settings.copy(microphone = false), screen)
                    }
                }
                askMicrophone.launch(Manifest.permission.RECORD_AUDIO)
                return
            }
            if (settings.gps == Library.Settings.GPS_HOST && !Vm.mayLocate(this@SettingsActivity)) {
                pendingSave = {
                    if (Vm.mayLocate(this@SettingsActivity)) {
                        askAndStore(name, settings, screen)
                    } else {
                        denied = this@SettingsActivity.getString(R.string.settings_message_saved_no_location)
                        askAndStore(name, settings.copy(gps = Library.Settings.GPS_OFF), screen)
                    }
                }
                askLocation.launch(
                    arrayOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION),
                )
                return
            }
            val message = denied ?: this@SettingsActivity.getString(R.string.settings_message_saved)
            denied = null
            store(name, settings, screen, message)
        }

        private fun store(name: String, settings: Library.Settings, screen: Library.Screen, ok: String) {
            val message = try {
                Library.updateContainer(Vm.containerDir(this@SettingsActivity, id), name, settings, screen)
                ok
            } catch (e: Exception) {
                this@SettingsActivity.getString(R.string.settings_message_not_saved, e.message)
            }
            reload(message)
        }

        override fun exportLogs() = createZip.launch(LogExport.fileName(id))

        override fun close() = finish()
    }
}
