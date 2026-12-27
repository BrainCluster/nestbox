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
import android.os.SystemClock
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

    /** The container whose `sensors` setting chooses host or simulated readings. */
    private val containerDir: File = socketFile.parentFile?.parentFile ?: socketFile.parentFile

    /** Sends the fixed readings while the setting is simulated; touched on [events] only. */
    private var simRun: Runnable? = null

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

    /**
     * On [events]: listens to the sensors in [mask] only. In simulated mode
     * ([Library.Settings.sensors]) the phone's sensors are not registered:
     * the sensors in [mask] get fixed readings at the asked period instead.
     */
    private fun subscribe(mask: Int, periodUs: Int) {
        manager.unregisterListener(this)
        simRun?.let { handler.removeCallbacks(it); simRun = null }
        listening.clear()
        if (closed || mask == 0) {
            Log.i(TAG, "guest sensors off")
            return
        }
        val period = periodUs.coerceIn(MIN_PERIOD_US, MAX_PERIOD_US)
        if (Library.settings(containerDir).sensors == Library.Settings.SENSORS_SIMULATED) {
            val every = (period / 1000).coerceAtLeast(5).toLong()
            val r = object : Runnable {
                override fun run() {
                    if (closed) return
                    for (kind in TYPES.keys) {
                        if (mask and (1 shl kind) == 0) continue
                        sendSample(kind, SIMULATED_READINGS[kind] ?: floatArrayOf(0f, 0f, 0f), SystemClock.elapsedRealtimeNanos())
                    }
                    handler.postDelayed(this, every)
                }
            }
            simRun = r
            handler.post(r)
            Log.i(TAG, "guest sensors simulated (${maskNames(mask)}) every $period us")
            return
        }
        for ((kind, type) in TYPES) {
            if (mask and (1 shl kind) == 0) continue
            val sensor = manager.getDefaultSensor(type) ?: continue
            if (manager.registerListener(this, sensor, period, handler)) listening[kind] = sensor
        }
        Log.i(TAG, "guest sensors ${listening.keys.sorted().joinToString { NAMES[it] }} every $period us")
    }

    /** The `--sensors` names of the kinds in [mask], for logging. */
    private fun maskNames(mask: Int): String =
        TYPES.keys.filter { mask and (1 shl it) != 0 }.joinToString(",") { NAMES[it] }

    override fun onSensorChanged(event: SensorEvent) {
        val kind = TYPES.entries.firstOrNull { it.value == event.sensor.type }?.key ?: return
        sendSample(kind, event.values, event.timestamp)
    }

    /** Sends one reading of [kind] to the guest: `Sample {kind, x, y, z, time_ns}`. */
    private fun sendSample(kind: Int, values: FloatArray, timestampNs: Long) {
        val out = socket ?: return
        packet.clear()
        packet.putInt(kind)
        for (i in 0 until 3) packet.putFloat(values[i])
        packet.putLong(timestampNs)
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
            simRun?.let { handler.removeCallbacks(it) }
            simRun = null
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

        /** The sensors the simulated mode offers: all three, whether or not this phone has them. */
        const val SIMULATED_NAMES = "accel,gyro,mag"

        /**
         * The fixed readings of the simulated mode, by kind: a phone lying
         * still on a table (acceleration 0, 0, 9.81 m/s²; gyroscope 0, 0, 0)
         * facing magnetic north (0, 42, 0 µT). The phone's own sensors are
         * not read.
         */
        private val SIMULATED_READINGS = mapOf(
            0 to floatArrayOf(0f, 0f, 9.81f),
            1 to floatArrayOf(0f, 0f, 0f),
            2 to floatArrayOf(0f, 42f, 0f),
        )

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
