package org.nestbox.app

import android.Manifest
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import kotlin.concurrent.thread

/** One virtual phone's settings (cards K7, K8) and its log export (K7). */
class SettingsActivity : ComponentActivity() {
    companion object {
        const val EXTRA_CONTAINER = "container"
    }

    private lateinit var id: String
    private var state by mutableStateOf<SettingsState?>(null)

    /** A save waiting for the answer to the microphone permission. */
    private var pendingSave: (() -> Unit)? = null

    private val askMicrophone = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        pendingSave?.invoke()
        pendingSave = null
    }

    private val createZip = registerForActivityResult(ActivityResultContracts.CreateDocument("application/zip")) { uri ->
        if (uri != null) export(uri)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        id = intent.getStringExtra(EXTRA_CONTAINER) ?: Vm.DEFAULT_CONTAINER
        setContent {
            NestboxTheme {
                Surface(modifier = Modifier.fillMaxSize()) {
                    state?.let { SettingsScreen(it, actions, Modifier.safeDrawingPadding()) }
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
                val out = contentResolver.openOutputStream(uri) ?: throw IllegalStateException("cannot open the file")
                val names = LogExport.write(this, id, out)
                "Saved ${names.size} files."
            } catch (e: Exception) {
                "Not saved: ${e.message}"
            }
            runOnUiThread { state = state?.copy(exporting = false, message = message) }
        }
    }

    private val actions = object : SettingsActions {
        override fun save(name: String, settings: Library.Settings, screen: Library.Screen) {
            // The microphone needs the permission; Android asks the user.
            if (settings.microphone && !Vm.mayRecord(this@SettingsActivity)) {
                pendingSave = {
                    if (Vm.mayRecord(this@SettingsActivity)) {
                        store(name, settings, screen, "Saved.")
                    } else {
                        store(
                            name, settings.copy(microphone = false), screen,
                            "Saved without the microphone: Nestbox may not record.",
                        )
                    }
                }
                askMicrophone.launch(Manifest.permission.RECORD_AUDIO)
                return
            }
            store(name, settings, screen, "Saved.")
        }

        private fun store(name: String, settings: Library.Settings, screen: Library.Screen, ok: String) {
            val message = try {
                Library.updateContainer(Vm.containerDir(this@SettingsActivity, id), name, settings, screen)
                ok
            } catch (e: Exception) {
                "Not saved: ${e.message}"
            }
            reload(message)
        }

        override fun exportLogs() = createZip.launch(LogExport.fileName(id))

        override fun close() = finish()
    }
}
