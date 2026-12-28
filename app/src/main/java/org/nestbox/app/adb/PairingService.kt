package org.nestbox.app.adb

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.SystemClock
import androidx.core.app.NotificationCompat
import androidx.core.app.RemoteInput
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Keeps pairing alive while the user is in Settings. The Settings pairing
 * dialog closes when another app opens, so the code is typed into this
 * notification's reply field instead. It runs only while the phone check's
 * pairing flow is open (the activity stops it when the user leaves the flow)
 * and gives up after five minutes.
 */
class PairingService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        ensureChannel()
        when (intent?.action) {
            ACTION_CODE -> {
                val code = RemoteInput.getResultsFromIntent(intent)?.getCharSequence(KEY_CODE)?.toString()
                if (code != null) submit(code)
            }
            ACTION_CANCEL -> {
                ProcessLimit.reset()
                finish()
            }
            else -> begin()
        }
        return START_NOT_STICKY
    }

    private var begun = false

    private fun begin() {
        val again = begun
        begun = true
        val type = if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0
        ServiceCompat.startForeground(
            this, NOTIFICATION_ID,
            notification(
                "Looking for the pairing screen",
                "Open Wireless debugging › Pair device with pairing code", false,
            ),
            type,
        )
        ProcessLimit.startDiscovery(this)
        if (again) return
        val expires = SystemClock.elapsedRealtime() + 5 * 60_000L
        scope.launch {
            ProcessLimit.state.collect { s ->
                when (s) {
                    is PairState.Ready -> update(
                        "Enter the pairing code",
                        "Type the 6 digits shown in Settings", true,
                    )
                    is PairState.Working -> update("${s.step}…", "Nestbox is setting up this phone", false)
                    PairState.Done -> {
                        update(
                            "Background process limit is off",
                            "Virtual phones can now run all their processes", false,
                        )
                        delay(4000)
                        finish()
                        return@collect
                    }
                    is PairState.Failed -> update("Could not finish setup", s.message, true)
                    PairState.Searching -> update(
                        "Looking for the pairing screen",
                        "Open Wireless debugging › Pair device with pairing code",
                        false,
                    )
                    PairState.Idle -> Unit
                }
                // The state, not a local flag, says whether an attempt is
                // running: a code from the dialog, a failure, retry.
                if (s !is PairState.Working && SystemClock.elapsedRealtime() >= expires) {
                    ProcessLimit.reset()
                    finish()
                }
            }
        }
        // Give up after 5 minutes so the notification does not linger. An
        // attempt in progress finishes first; the state collector above ends
        // the service as soon as it leaves Working after the deadline.
        scope.launch {
            delay(5 * 60_000)
            if (ProcessLimit.state.value !is PairState.Working) {
                ProcessLimit.reset()
                finish()
            }
        }
    }

    private fun submit(code: String) {
        ProcessLimit.start(this, code)
    }

    private fun update(title: String, text: String, askCode: Boolean) {
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification(title, text, askCode))
    }

    private fun notification(title: String, text: String, askCode: Boolean): android.app.Notification {
        val cancel = PendingIntent.getService(
            this, 1, Intent(this, PairingService::class.java).setAction(ACTION_CANCEL), PendingIntent.FLAG_IMMUTABLE,
        )
        val b = NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setOngoing(true)
            .setOnlyAlertOnce(!askCode)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .addAction(0, "Cancel", cancel)
        if (askCode) {
            val reply = PendingIntent.getService(
                this, 2, Intent(this, PairingService::class.java).setAction(ACTION_CODE),
                PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            val input = RemoteInput.Builder(KEY_CODE).setLabel("Pairing code").build()
            b.addAction(NotificationCompat.Action.Builder(0, "Enter code", reply).addRemoteInput(input).build())
        }
        return b.build()
    }

    private fun ensureChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL, "Wireless debugging pairing", NotificationManager.IMPORTANCE_LOW),
        )
    }

    private fun finish() {
        ProcessLimit.stopDiscovery()
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        scope.cancel()
        ProcessLimit.cancelAttempt()
        ProcessLimit.stopDiscovery()
        super.onDestroy()
    }

    companion object {
        private const val CHANNEL = "nb-pairing"
        private const val NOTIFICATION_ID = 900
        private const val KEY_CODE = "code"
        private const val ACTION_CODE = "org.nestbox.app.action.PAIR_CODE"
        private const val ACTION_CANCEL = "org.nestbox.app.action.PAIR_CANCEL"

        fun start(context: Context) {
            ContextCompat.startForegroundService(context, Intent(context, PairingService::class.java))
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, PairingService::class.java))
        }
    }
}
