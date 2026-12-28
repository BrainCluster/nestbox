package org.nestbox.app

import android.content.Context
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.net.LocalSocket
import android.net.LocalSocketAddress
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
 * longitude and altitude (three little-endian doubles, `devipc::gps::Fix`).
 * [VmService] starts it while the guest runs, for a virtual phone whose GPS
 * is Host; the supervisor keeps the latest fix and answers the guest's
 * `qemud:gps` with it.
 *
 * Started only when the app may use location. Every enabled provider is
 * listened to: the phone decides which one knows its position (GPS, network,
 * fused). Each provider's last known location is sent at once, so the guest
 * has a position until the next fix arrives.
 */
class LocationBridge private constructor(context: Context, private val socketFile: File) : LocationListener {
    private val manager = context.getSystemService(LocationManager::class.java)
    private val events = HandlerThread("nb-location").apply { start() }
    private val handler = Handler(events.looper)

    @Volatile
    private var socket: LocalSocket? = null

    @Volatile
    private var closed = false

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
            try {
                val buf = ByteArray(16)
                while (!closed && s.inputStream.read(buf) >= 0) {
                }
            } catch (_: IOException) {
            }
            socket = null
            try {
                s.close()
            } catch (_: IOException) {
            }
        }
    }

    /** Listens to the phone's enabled location providers; on [events]. */
    private fun listen() {
        if (closed) return
        try {
            for (provider in manager.getProviders(true)) {
                manager.getLastKnownLocation(provider)?.let { onLocationChanged(it) }
                manager.requestLocationUpdates(provider, MIN_TIME_MS, 0f, this, handler.looper)
            }
        } catch (e: SecurityException) {
            Log.w(TAG, "no phone location: $e")
        } catch (e: Exception) {
            Log.w(TAG, "no phone location: $e")
        }
    }

    override fun onLocationChanged(location: Location) {
        val s = socket ?: return
        val b = ByteBuffer.allocate(PACKET_BYTES).order(ByteOrder.LITTLE_ENDIAN)
        b.putDouble(location.latitude)
        b.putDouble(location.longitude)
        b.putDouble(if (location.hasAltitude()) location.altitude else 0.0)
        try {
            s.outputStream.write(b.array())
        } catch (e: IOException) {
            Log.w(TAG, "guest gps: $e")
            socket = null
            try {
                s.close()
            } catch (_: IOException) {
            }
        }
    }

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

        /** `devipc::gps::Fix::LEN`: latitude, longitude, altitude. */
        private const val PACKET_BYTES = 24

        /** Starts delivering the phone's location to the guest's supervisor. */
        fun start(context: Context, socketFile: File): LocationBridge = LocationBridge(context, socketFile)
    }
}
