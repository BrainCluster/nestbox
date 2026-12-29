package org.nestbox.app.adb

import android.content.Context
import android.util.Log
import io.github.muntashirakon.adb.android.AdbMdns
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.nestbox.app.AppLanguageStore
import org.nestbox.app.DeviceChecks
import org.nestbox.app.R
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
        startMdns(context)
    }

    /** Starts mDNS discovery without changing the visible state, for a retry. */
    private fun startMdns(context: Context) {
        mdns = AdbMdns(context.applicationContext, AdbMdns.SERVICE_TYPE_TLS_PAIRING) { addr: InetAddress?, port: Int ->
            Log.i(TAG, "pairing service: $addr:$port")
            if (port > 0) {
                val ready = PairState.Ready(addr?.hostAddress ?: "127.0.0.1", port)
                endpoint = ready
                if (_state.value.let { it is PairState.Searching || it is PairState.Ready || it is PairState.Failed }) {
                    _state.value = ready
                }
            } else {
                // The pairing screen closed: forget its port, and a Ready
                // notification goes back to looking for the next screen.
                endpoint = null
                if (_state.value is PairState.Ready) _state.value = PairState.Searching
            }
        }.also { it.start() }
    }

    /**
     * True while a pairing screen is still to be found: before the first one
     * appears, or after a failure whose screen has gone.
     */
    fun waitingForScreen(): Boolean {
        val s = _state.value
        return s is PairState.Searching || (s is PairState.Failed && endpoint == null)
    }

    /**
     * Re-registers mDNS discovery. NsdManager can keep a known service name
     * in its cache and then not call onServiceFound for the next pairing
     * screen (the same service name again, with a new port). A fresh listener
     * is told about the cached service. The gap lets NsdManager finish
     * unregistering the old listener before it starts the new one.
     */
    suspend fun refreshDiscovery(context: Context) {
        stopDiscovery()
        delay(NSD_RESTART_MS)
        // Something else started discovery in the meantime (for example after
        // a failed attempt); keep that listener instead of replacing it.
        if (mdns != null) return
        when (_state.value) {
            is PairState.Searching, is PairState.Ready, is PairState.Failed, is PairState.Working -> startMdns(context)
            else -> {}
        }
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
        val app = AppLanguageStore.wrap(context.applicationContext)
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
            _state.value = PairState.Failed(context.getString(R.string.pair_no_endpoint))
            return@withContext false
        }
        val adb = NestboxAdb.newIdentity()
        connection = adb
        var paired = false
        try {
            ensureActive()
            _state.value = PairState.Working(context.getString(R.string.pair_step_pairing))
            val accepted = try {
                adb.pair(ready.host, ready.port, code.trim())
            } catch (e: java.net.ConnectException) {
                // Discovery can report a closed dialog's port first; wait briefly for the open one.
                Log.w(TAG, "pairing port ${ready.port} refused, waiting for a newer one")
                val newer = waitForOtherPort(ready.port) ?: throw e
                adb.pair(newer.host, newer.port, code.trim())
            }
            if (!accepted) error(context.getString(R.string.pair_refused))
            paired = true
            ensureActive()
            endpoint = null

            _state.value = PairState.Working(context.getString(R.string.pair_step_connecting))
            if (!adb.isConnected && !adb.connectTls(context, 15_000)) {
                error(context.getString(R.string.pair_connect_failed))
            }
            ensureActive()

            _state.value = PairState.Working(context.getString(R.string.pair_step_turning_off))
            val commands = DeviceChecks.phantomCommands(android.os.Build.VERSION.SDK_INT)
            val out = StringBuilder()
            for (command in commands) {
                ensureActive()
                out.append(shell(adb, command))
            }
            val text = out.toString()
            if (text.contains("denial", true) || text.contains("SecurityException")) {
                error(context.getString(R.string.pair_blocked))
            }
            ensureActive()
            val read = shell(adb, DeviceChecks.PHANTOM_READ)
            val p = DeviceChecks.parsePhantom(read)
            val lifted = p.read &&
                (p.monitorDisabled == true || (p.limit ?: DeviceChecks.PHANTOM_DEFAULT) >= DeviceChecks.PHANTOM_OK)
            if (!lifted) error(context.getString(R.string.pair_not_changed, read.trim().take(120)))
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
    /** How long NsdManager gets to finish unregistering discovery before it is started again. */
    private const val NSD_RESTART_MS = 600L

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
