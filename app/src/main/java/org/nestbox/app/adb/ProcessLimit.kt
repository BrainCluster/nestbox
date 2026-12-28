package org.nestbox.app.adb

import android.content.Context
import android.util.Log
import io.github.muntashirakon.adb.android.AdbMdns
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.nestbox.app.DeviceChecks
import java.net.InetAddress

/** Progress of pairing with Wireless debugging and lifting the background process limit. */
sealed interface PairState {
    data object Idle : PairState
    /** Waiting for the "Pair device with pairing code" screen to appear on the network. */
    data object Searching : PairState
    data class Ready(val host: String, val port: Int) : PairState
    data class Working(val step: String) : PairState
    data object Done : PairState
    data class Failed(val message: String) : PairState
}

/**
 * The state discovery starts in. After a failure that happened after pairing,
 * discovery is started again for the next pairing code: the failure has to
 * stay on screen until a new pairing screen is found, or its reason would be
 * replaced by [PairState.Searching] at once.
 */
internal fun discoveryStartState(current: PairState): PairState =
    if (current is PairState.Failed) current else PairState.Searching

/**
 * Android 12+ kills an app's child processes past 32, and a booted guest runs
 * 60+. The limit is a global setting only the shell user can change, so
 * Nestbox pairs with the phone's own Wireless debugging (like LADB, no PC)
 * and runs the same three commands as the root and Shizuku paths.
 *
 * The ADB identity is made for one attempt ([NestboxAdb.newIdentity]) and
 * never written to disk; after the attempt it is dropped. Only
 * [DeviceChecks.phantomCommands] and [DeviceChecks.PHANTOM_READ] are run.
 */
object ProcessLimit {
    private val _state = MutableStateFlow<PairState>(PairState.Idle)
    val state: StateFlow<PairState> = _state.asStateFlow()
    private var mdns: AdbMdns? = null

    /** Last pairing endpoint seen, so a wrong code can be retried after a failure. */
    private var endpoint: PairState.Ready? = null

    /** The current attempt's job; Cancel cancels this, not just the UI. */
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var attempt: kotlinx.coroutines.Job? = null

    /** The ADB client of the attempt, so Cancel can close it and unblock its calls. */
    @Volatile
    private var connection: NestboxAdb? = null

    fun startDiscovery(context: Context) {
        if (mdns?.isRunning == true) return
        _state.value = discoveryStartState(_state.value)
        mdns = AdbMdns(context.applicationContext, AdbMdns.SERVICE_TYPE_TLS_PAIRING) { addr: InetAddress?, port: Int ->
            Log.i(TAG, "pairing service: $addr:$port")
            if (port > 0) {
                val ready = PairState.Ready(addr?.hostAddress ?: "127.0.0.1", port)
                endpoint = ready
                if (_state.value.let { it is PairState.Searching || it is PairState.Ready || it is PairState.Failed }) {
                    _state.value = ready
                }
            }
        }.also { it.start() }
    }

    fun stopDiscovery() {
        mdns?.stop()
        mdns = null
    }

    fun reset() {
        cancelAttempt()
        stopDiscovery()
        endpoint = null
        _state.value = PairState.Idle
    }

    /** Starts pairing with [code] in the attempt job; a new code replaces an old attempt. */
    fun start(context: Context, code: String) {
        cancelAttempt()
        val app = context.applicationContext
        attempt = scope.launch { pairAndFix(app, code) }
    }

    /**
     * Cancels the attempt and closes its ADB connection. Cancelling the job
     * alone is not enough: libadb blocks in socket calls, so the connection
     * has to be closed to let them return and [pairAndFix] to see that it is
     * cancelled. Runs on IO; cancel is called on the main thread.
     */
    fun cancelAttempt() {
        attempt?.cancel()
        attempt = null
        val adb = connection
        connection = null
        if (adb != null) scope.launch { runCatching { adb.disconnect() } }
    }

    /** Pairs with [code] (6 digits from the Settings dialog), connects and lifts the limit. */
    private suspend fun pairAndFix(context: Context, code: String): Boolean = withContext(Dispatchers.IO) {
        val ready = _state.value as? PairState.Ready ?: endpoint
        if (ready == null) {
            _state.value = PairState.Failed("Open Wireless debugging › Pair device with pairing code first.")
            return@withContext false
        }
        val adb = NestboxAdb.newIdentity()
        connection = adb
        var paired = false
        try {
            ensureActive()
            _state.value = PairState.Working("Pairing")
            val accepted = try {
                adb.pair(ready.host, ready.port, code.trim())
            } catch (e: java.net.ConnectException) {
                // Discovery can report a closed dialog's port first; wait briefly for the open one.
                Log.w(TAG, "pairing port ${ready.port} refused, waiting for a newer one")
                val newer = waitForOtherPort(ready.port) ?: throw e
                adb.pair(newer.host, newer.port, code.trim())
            }
            if (!accepted) error("Pairing was refused. Check the code and try again.")
            paired = true
            ensureActive()
            stopDiscovery()
            endpoint = null

            _state.value = PairState.Working("Connecting")
            if (!adb.isConnected && !adb.connectTls(context, 15_000)) {
                error("Could not connect. Keep Wireless debugging on and try again.")
            }
            ensureActive()

            _state.value = PairState.Working("Turning off the limit")
            val commands = DeviceChecks.phantomCommands(android.os.Build.VERSION.SDK_INT)
            val out = StringBuilder()
            for (command in commands) {
                ensureActive()
                out.append(shell(adb, command))
            }
            val text = out.toString()
            if (text.contains("denial", true) || text.contains("SecurityException")) {
                error(
                    "The phone refused the change. On HyperOS, turn on \"USB debugging (Security settings)\" " +
                        "in Developer options, then try again.",
                )
            }
            ensureActive()
            val read = shell(adb, DeviceChecks.PHANTOM_READ)
            val p = DeviceChecks.parsePhantom(read)
            val lifted = p.read &&
                (p.monitorDisabled == true || (p.limit ?: DeviceChecks.PHANTOM_DEFAULT) >= DeviceChecks.PHANTOM_OK)
            if (!lifted) error("The setting did not change: ${read.trim().take(120)}")
            // The phone check cannot read the setting without root or Shizuku;
            // remember what this privileged change left, so it shows "OK".
            ensureActive()
            context.getSharedPreferences("device-checks", Context.MODE_PRIVATE).edit()
                .putBoolean("phantomRead", true)
                .putInt("phantomLimit", p.limit ?: DeviceChecks.PHANTOM_MAX)
                .putBoolean("phantomMonitorDisabled", p.monitorDisabled == true)
                .apply()
            _state.value = PairState.Done
            true
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            // Closing the connection on Cancel can make a blocked call throw;
            // the attempt is cancelled, so that is not a failure to show.
            ensureActive()
            _state.value = PairState.Failed(e.message ?: e.javaClass.simpleName)
            // The pairing worked but connecting or a command failed: the
            // pairing port cannot be reused, so look for a new pairing
            // screen again (the user can enter its code without reopening
            // this dialog).
            if (paired) startDiscovery(context)
            false
        } finally {
            if (connection === adb) connection = null
            runCatching { adb.disconnect() }
        }
    }

    private suspend fun waitForOtherPort(old: Int): PairState.Ready? {
        repeat(20) {
            endpoint?.takeIf { it.port != old }?.let { return it }
            kotlinx.coroutines.delay(250)
        }
        return null
    }

    private const val TAG = "NestboxPairing"

    /** Runs [command] and returns its output. libadb ends a finished command with "Stream closed", not EOF. */
    private fun shell(adb: NestboxAdb, command: String): String =
        adb.openStream("shell:$command").use { stream ->
            val out = java.io.ByteArrayOutputStream()
            val input = stream.openInputStream()
            val buf = ByteArray(4096)
            try {
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                }
            } catch (e: java.io.IOException) {
                if (!stream.isClosed && out.size() == 0) throw e
            }
            out.toString(Charsets.UTF_8.name())
        }
}
