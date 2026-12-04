package org.nestbox.app

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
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
 * The phone's motion sensors for the guest (card D5, docs/specs/sensors.md).
 *
 * Connects to the container's `sensors` socket. The supervisor says which
 * sensors the guest has enabled and how often it wants readings
 * (`nb-abi devipc::sensors::Subscribe`); this listens to those sensors only
 * and sends every reading (`Sample`). Runs while the guest's display is
 * shown ([DisplayActivity]): a guest in the background gets no readings and
 * keeps the phone's sensors off.
 *
 * The phone's axes are the guest's: both are portrait-natural, and the
 * display always shows the guest in its own orientation (display-input.md
 * section 11).
 */
class SensorBridge private constructor(context: Context, private val socketFile: File) : SensorEventListener {
    private val manager = context.getSystemService(SensorManager::class.java)
    private val events = HandlerThread("nb-sensors").apply { start() }
    private val handler = Handler(events.looper)

    @Volatile
    private var socket: LocalSocket? = null

    @Volatile
    private var closed = false

    /** Sensors listened to now, by kind; touched on [events] only. */
    private val listening = HashMap<Int, Sensor>()
    private val packet = ByteBuffer.allocate(SAMPLE_BYTES).order(ByteOrder.LITTLE_ENDIAN)

    private val reader = thread(name = "nb-sensors-link") { serve() }

    /**
     * Serves each guest in turn until [close]: the display stays open while
     * its guest restarts, and the new guest's supervisor makes a new socket.
     * Between guests, tries again every [RETRY_MS].
     */
    private fun serve() {
        var missing = false
        while (!closed) {
            val s = LocalSocket(LocalSocket.SOCKET_SEQPACKET)
            try {
                s.connect(LocalSocketAddress(socketFile.path, LocalSocketAddress.Namespace.FILESYSTEM))
            } catch (e: IOException) {
                // The guest has stopped or is starting.
                if (!missing) Log.i(TAG, "no guest sensors yet: $e")
                missing = true
                s.close()
                try {
                    Thread.sleep(RETRY_MS)
                } catch (_: InterruptedException) {
                    return
                }
                continue
            }
            missing = false
            serveOne(s)
            socket = null
            try {
                s.close()
            } catch (_: IOException) {
            }
        }
    }

    /** Reads one supervisor's subscriptions until [close] or a hang-up. */
    private fun serveOne(s: LocalSocket) {
        socket = s
        if (closed) return
        val buf = ByteArray(64)
        try {
            val input = s.inputStream
            while (!closed) {
                val n = input.read(buf)
                if (n <= 0) break
                if (n != SUBSCRIBE_BYTES) continue
                val b = ByteBuffer.wrap(buf, 0, n).order(ByteOrder.LITTLE_ENDIAN)
                val mask = b.int
                val periodUs = b.int
                handler.post { subscribe(mask, periodUs) }
            }
        } catch (e: IOException) {
            if (!closed) Log.w(TAG, "guest sensors: $e")
        }
        handler.post { subscribe(0, 0) }
    }

    /** On [events]: listens to the sensors in [mask] only. */
    private fun subscribe(mask: Int, periodUs: Int) {
        manager.unregisterListener(this)
        listening.clear()
        if (closed || mask == 0) {
            Log.i(TAG, "guest sensors off")
            return
        }
        val period = periodUs.coerceIn(MIN_PERIOD_US, MAX_PERIOD_US)
        for ((kind, type) in TYPES) {
            if (mask and (1 shl kind) == 0) continue
            val sensor = manager.getDefaultSensor(type) ?: continue
            if (manager.registerListener(this, sensor, period, handler)) listening[kind] = sensor
        }
        Log.i(TAG, "guest sensors ${listening.keys.sorted().joinToString { NAMES[it] }} every $period us")
    }

    override fun onSensorChanged(event: SensorEvent) {
        val kind = TYPES.entries.firstOrNull { it.value == event.sensor.type }?.key ?: return
        val out = socket ?: return
        packet.clear()
        packet.putInt(kind)
        for (i in 0 until 3) packet.putFloat(event.values[i])
        packet.putLong(event.timestamp)
        try {
            out.outputStream.write(packet.array())
        } catch (_: IOException) {
            // The guest stopped; the reader ends and turns the sensors off.
        }
    }

    override fun onAccuracyChanged(sensor: Sensor, accuracy: Int) {}

    /** Stops listening and closes the connection. */
    fun close() {
        closed = true
        reader.interrupt() // waiting between guests
        try {
            socket?.shutdownInput()
        } catch (_: IOException) {
        }
        handler.post {
            manager.unregisterListener(this)
            listening.clear()
            try {
                socket?.close()
            } catch (_: IOException) {
            }
            events.quitSafely()
        }
    }

    companion object {
        private const val TAG = "NestboxSensors"

        /** nb-abi devipc::sensors. */
        private const val SUBSCRIBE_BYTES = 8
        private const val SAMPLE_BYTES = 24
        private const val MIN_PERIOD_US = 5000
        private const val MAX_PERIOD_US = 500_000
        private const val RETRY_MS = 1000L

        /** Kinds (bit numbers) to Android's sensor types. */
        private val TYPES = linkedMapOf(
            0 to Sensor.TYPE_ACCELEROMETER,
            1 to Sensor.TYPE_GYROSCOPE,
            2 to Sensor.TYPE_MAGNETIC_FIELD,
        )

        /** `nb-run --sensors` names, by kind. */
        private val NAMES = listOf("accel", "gyro", "mag")

        /** Serves the guest behind [socket] until [close]. */
        fun start(context: Context, socket: File) = SensorBridge(context.applicationContext, socket)

        /**
         * This phone's motion sensors as `nb-run --sensors` takes them
         * (`accel,gyro,mag`), or null if it has none.
         */
        fun available(context: Context): String? {
            val m = context.getSystemService(SensorManager::class.java) ?: return null
            return TYPES.filter { m.getDefaultSensor(it.value) != null }.keys
                .joinToString(",") { NAMES[it] }.ifEmpty { null }
        }
    }
}
