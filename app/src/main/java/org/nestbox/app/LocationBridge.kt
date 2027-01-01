package org.nestbox.app

import android.content.Context
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.concurrent.thread

/**
 * The phone's location for the guest (host GPS, docs/specs/gps.md).
 *
 * Connects to the container's `run/gps` socket (nb-abi `devipc::GPS_SOCK`)
 * and sends every new location from the phone's LocationManager as latitude,
 * longitude, altitude, speed and bearing (five little-endian doubles,
 * `devipc::gps::Fix`).
 * [VmService] starts it while the guest runs, for a virtual phone whose GPS
 * is Host; the supervisor keeps the latest fix and answers the guest's
 * `qemud:gps` with it.
 *
 * Started only when the app may use location. On Android 12 and later the
 * phone's fused provider is used alone when it exists; otherwise every
 * provider is listened to and a fix is kept only when it is better than the
 * one before by age and accuracy ([isBetterLocation]). The listeners are
 * registered whether or not location is on, so turning it on later works.
 * The best last known location is kept and sent whenever the supervisor's
 * socket is there (it normally is not yet when the providers first answer).
 */
class LocationBridge private constructor(context: Context, private val socketFile: File) : LocationListener {
    private val manager = context.getSystemService(LocationManager::class.java)
    private val events = HandlerThread("nb-location").apply { start() }
    private val handler = Handler(events.looper)

    @Volatile
    private var socket: LocalSocket? = null

    @Volatile
    private var closed = false

    /** The best fix so far; read and written on [events] only. */
    private var latest: Location? = null

    private val link = thread(name = "nb-location-link") { serve() }

    init {
        handler.post { listen() }
    }

    /**
     * Keeps a connection to the supervisor's `run/gps` for as long as it
     * lives: the socket may not exist yet when the service starts this, and
     * a new guest makes a new one. The supervisor sends nothing back, so a
     * read returning end of file means it is gone: connect again.
     */
    private fun serve() {
        while (!closed) {
            val s = LocalSocket(LocalSocket.SOCKET_SEQPACKET)
            try {
                s.connect(LocalSocketAddress(socketFile.path, LocalSocketAddress.Namespace.FILESYSTEM))
            } catch (e: IOException) {
                try {
                    s.close()
                } catch (_: IOException) {
                }
                try {
                    Thread.sleep(RETRY_MS)
                } catch (_: InterruptedException) {
                    return
                }
                continue
            }
            socket = s
            handler.post { sendLatest() }
            try {
                val buf = ByteArray(16)
                while (!closed && s.inputStream.read(buf) >= 0) {
                }
            } catch (_: IOException) {
            }
            if (socket === s) socket = null
            try {
                s.close()
            } catch (_: IOException) {
            }
        }
    }

    /** Listens to the phone's location providers, whether or not they are enabled; on [events]. */
    private fun listen() {
        if (closed) return
        try {
            val providers = providersToListen(Build.VERSION.SDK_INT, manager.getProviders(false))
            Log.i(TAG, "listening to location providers: $providers")
            for (provider in providers) {
                // While location is off a provider's old last known fix must
                // not leak to the guest; the listener still catches it when
                // location is turned on later.
                if (manager.isProviderEnabled(provider)) {
                    manager.getLastKnownLocation(provider)?.let { offer(it) }
                }
                manager.requestLocationUpdates(provider, MIN_TIME_MS, 0f, this, handler.looper)
            }
        } catch (e: SecurityException) {
            Log.w(TAG, "no phone location: $e")
        } catch (e: Exception) {
            Log.w(TAG, "no phone location: $e")
        }
    }

    /**
     * Keeps [location] when it is a better fix than the latest and sends it.
     * A fix that is older or clearly less accurate does not replace a good one.
     */
    private fun offer(location: Location) {
        val current = latest ?: return keep(location)
        val accuracy = if (location.hasAccuracy()) location.accuracy else Float.MAX_VALUE
        val currentAccuracy = if (current.hasAccuracy()) current.accuracy else Float.MAX_VALUE
        if (isBetterLocation(
                location.time, accuracy, location.provider,
                current.time, currentAccuracy, current.provider,
            )
        ) keep(location)
    }

    private fun keep(location: Location) {
        latest = location
        sendLatest()
    }

    /** An accepted location only: [latest] is the one to send. On [events]. */
    private fun sendLatest() {
        val location = latest ?: return
        val s = socket ?: return
        val b = ByteBuffer.allocate(PACKET_BYTES).order(ByteOrder.LITTLE_ENDIAN)
        b.putDouble(location.latitude)
        b.putDouble(location.longitude)
        b.putDouble(if (location.hasAltitude()) location.altitude else 0.0)
        b.putDouble(if (location.hasSpeed()) location.speed.toDouble() else 0.0)
        b.putDouble(if (location.hasBearing()) location.bearing.toDouble() else 0.0)
        try {
            s.outputStream.write(b.array())
        } catch (e: IOException) {
            Log.w(TAG, "guest gps: $e")
            if (socket === s) socket = null
            try {
                s.close()
            } catch (_: IOException) {
            }
        }
    }

    override fun onLocationChanged(location: Location) {
        offer(location)
    }

    // Android 10 still wants these three methods; the interface only gave them
    // default bodies from API 30 on. Without them it throws AbstractMethodError
    // in the :vm process as soon as a provider changes.
    override fun onProviderEnabled(provider: String) {
        // A request made while location was off is not always resumed by the
        // fused provider when location is turned on later, so ask again. On
        // [events], as listen() is.
        Log.i(TAG, "location provider enabled: $provider")
        handler.post { listen() }
    }

    override fun onProviderDisabled(provider: String) {}

    @Deprecated("Deprecated in Java")
    override fun onStatusChanged(provider: String?, status: Int, extras: Bundle?) {}

    /** Stops listening and closes the connection. */
    fun close() {
        if (closed) return
        closed = true
        try {
            manager.removeUpdates(this)
        } catch (_: Exception) {
        }
        try {
            socket?.close()
        } catch (_: IOException) {
        }
        events.quitSafely()
    }

    companion object {
        private const val TAG = "NestboxGps"

        /** The app sends a fix at most this often; the supervisor's sentences are one a second. */
        private const val MIN_TIME_MS = 1000L

        private const val RETRY_MS = 100L

        /** `devipc::gps::Fix::LEN`: latitude, longitude, altitude, speed, bearing. */
        private const val PACKET_BYTES = 40

        /** Starts delivering the phone's location to the guest's supervisor. */
        fun start(context: Context, socketFile: File): LocationBridge = LocationBridge(context, socketFile)
    }
}

/**
 * The providers to ask for updates: on Android 12 and later the fused provider
 * alone when the phone has it. Otherwise the fixes of all providers are
 * compared with [isBetterLocation], so a coarse network fix does not replace a
 * good GPS one and an old last known location does not replace a newer fix.
 */
internal fun providersToListen(api: Int, providers: List<String>): List<String> =
    if (api >= Build.VERSION_CODES.S && LocationManager.FUSED_PROVIDER in providers) {
        listOf(LocationManager.FUSED_PROVIDER)
    } else {
        providers
    }

/**
 * Whether a fix should replace the one before it. This is the comparison from
 * Android's "Making Your App Location-Aware" guidance: a fix over two minutes
 * newer wins; a fix over two minutes older loses; otherwise the more accurate
 * fix wins, then one that is newer without being less accurate, or newer by
 * less than 200 m of accuracy from the same provider.
 */
internal fun isBetterLocation(
    candidateTimeMs: Long, candidateAccuracyM: Float, candidateProvider: String?,
    currentTimeMs: Long, currentAccuracyM: Float, currentProvider: String?,
): Boolean {
    val timeDelta = candidateTimeMs - currentTimeMs
    if (timeDelta > TWO_MINUTES_MS) return true
    if (timeDelta < -TWO_MINUTES_MS) return false
    val accuracyDelta = candidateAccuracyM - currentAccuracyM
    if (accuracyDelta < 0f) return true
    if (timeDelta <= 0) return false
    if (accuracyDelta <= 0f) return true
    return accuracyDelta <= 200f && candidateProvider == currentProvider
}

private const val TWO_MINUTES_MS = 2 * 60_000L
