package org.nestbox.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** Start, show and stop the one guest. The container manager comes in M5. */
class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            // The guest runs in a foreground service, whose notification is
            // the user's way back to it.
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
        setContent {
            MaterialTheme {
                Surface(modifier = Modifier.fillMaxSize()) {
                    var installed by remember { mutableStateOf(Vm.isInstalled(this)) }
                    var running by remember { mutableStateOf(false) }
                    LaunchedEffect(Unit) {
                        while (true) {
                            // Asking the supervisor is socket I/O: off the UI thread.
                            val (i, r) = withContext(Dispatchers.IO) {
                                Pair(Vm.isInstalled(this@MainActivity), Vm.isRunning(this@MainActivity))
                            }
                            installed = i
                            running = r
                            delay(500)
                        }
                    }
                    Column(
                        modifier = Modifier.fillMaxSize().safeDrawingPadding().padding(24.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Text("Nestbox", style = MaterialTheme.typography.headlineMedium)
                        Text(
                            when {
                                !installed -> "No guest system is installed yet."
                                running -> "The guest is running."
                                else -> "The guest is stopped."
                            },
                        )
                        if (installed && !running) {
                            Button(onClick = { Vm.start(this@MainActivity) }) { Text("Start guest") }
                        }
                        if (running) {
                            Button(onClick = {
                                startActivity(Intent(this@MainActivity, DisplayActivity::class.java))
                            }) { Text("Open display") }
                            OutlinedButton(onClick = { Vm.stop(this@MainActivity) }) { Text("Stop guest") }
                        }
                    }
                }
            }
        }
    }
}
