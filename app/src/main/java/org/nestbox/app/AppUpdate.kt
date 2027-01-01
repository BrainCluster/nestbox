package org.nestbox.app

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import java.io.File
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import kotlin.concurrent.thread

/**
 * Updates the app from its own release (docs/specs/release.md section 6):
 * downloads the APK [Updates.check] found, checks it, stops the virtual
 * phones and hands it to Android's installer, which asks the user. Android
 * replaces an app only with one of the same signing key; the checks here are
 * there to say what is wrong before anything is stopped.
 */
object AppUpdate {
    sealed interface State {
        data object Idle : State
        data class Downloading(val done: Long, val total: Long) : State
        /** Checking, stopping the phones, or Android asks. */
        data object Installing : State
        data class Failed(val reason: Updates.Reason) : State
    }

    private val _state = MutableStateFlow<State>(State.Idle)
    val state: StateFlow<State> = _state

    /** Android's question, for the activity to show while it is in front. */
    private val _question = MutableStateFlow<Intent?>(null)
    val question: StateFlow<Intent?> = _question

    private const val STOP_MS = 60_000L

    @Volatile private var cancelled = false

    /** Stops waiting for Android's answer to the committed session. */
    @Volatile private var withdraw: (() -> Unit)? = null

    private class Problem(val reason: Updates.Reason) : Exception()
    private class Cancelled : Exception()

    private fun problem(id: Int, vararg args: Any) = Problem(Updates.Reason.Resource(id, args.toList()))

    private val running get() = _state.value is State.Downloading || _state.value is State.Installing

    /** Starts the update to [apk] unless one runs. [open]: its bytes. */
    @Synchronized
    fun start(context: Context, apk: Updates.Apk, open: (Updates.Apk) -> InputStream = ::download) {
        if (running) return
        val app = context.applicationContext
        cancelled = false
        withdraw = null
        _state.value = State.Downloading(0, apk.size)
        thread(name = "nb-app-update") {
            val file = File(dir(app), "nestbox.apk")
            try {
                file.parentFile?.mkdirs()
                open(apk).use { fetch(it, file, apk) }
                _state.value = State.Installing
                check(app, file)
                stopPhones()
                install(app, file)
            } catch (_: Cancelled) {
                _state.value = State.Idle
            } catch (e: Problem) {
                _state.value = State.Failed(e.reason)
            } catch (e: Exception) {
                Log.e(Vm.TAG, "the update failed", e)
                _state.value = State.Failed(Updates.Reason.Text(e.message ?: e.javaClass.simpleName))
            } finally {
                file.delete()
            }
        }
    }

    /** Stops the update, also while Android asks. */
    fun cancel() {
        cancelled = true
        withdraw?.invoke()
    }

    /** Forgets the last failure, and what an update that was killed left behind. */
    @Synchronized
    fun reset(context: Context) {
        if (running) return
        _state.value = State.Idle
        dir(context).deleteRecursively()
        val installer = context.packageManager.packageInstaller
        for (s in installer.mySessions) runCatching { installer.abandonSession(s.sessionId) }
    }

    fun questionShown() {
        _question.value = null
    }

    private fun dir(context: Context) = File(context.cacheDir, "update")

    private fun download(apk: Updates.Apk): InputStream {
        val c = URL(apk.url).openConnection() as HttpURLConnection
        c.connectTimeout = 20_000
        c.readTimeout = 60_000
        val code = c.responseCode
        if (code != 200) {
            c.disconnect()
            throw problem(R.string.updates_github_answered, code)
        }
        return c.inputStream
    }

    private fun fetch(src: InputStream, to: File, apk: Updates.Apk) {
        val sha = MessageDigest.getInstance("SHA-256")
        val buf = ByteArray(1 shl 16)
        var done = 0L
        var shown = 0L
        to.outputStream().use { out ->
            while (true) {
                if (cancelled) throw Cancelled()
                val n = src.read(buf)
                if (n < 0) break
                done += n
                if (done > apk.size) throw problem(R.string.app_update_damaged)
                out.write(buf, 0, n)
                sha.update(buf, 0, n)
                if (done - shown >= 1 shl 18) {
                    shown = done
                    _state.value = State.Downloading(done, apk.size)
                }
            }
        }
        if (cancelled) throw Cancelled()
        if (done != apk.size || sha.digest().joinToString("") { "%02x".format(it) } != apk.sha256) {
            throw problem(R.string.app_update_damaged)
        }
    }

    /** What [wrong] compares. */
    data class Identity(val packageName: String, val version: Long, val signers: Set<String>)

    /** Why [new] cannot replace [own], if so. */
    fun wrong(own: Identity, new: Identity): Int? = when {
        new.packageName != own.packageName -> R.string.app_update_other_app
        // Left to the installer if Android could not read them.
        new.signers.isNotEmpty() && own.signers.isNotEmpty() && new.signers.intersect(own.signers).isEmpty() ->
            R.string.app_update_other_key
        new.version <= own.version -> R.string.app_update_not_newer
        else -> null
    }

    private fun identity(p: PackageInfo) = Identity(
        p.packageName,
        p.longVersionCode,
        p.signingInfo?.let { if (it.hasMultipleSigners()) it.apkContentsSigners else it.signingCertificateHistory }
            .orEmpty().map { it.toCharsString() }.toSet(),
    )

    private fun check(context: Context, file: File) {
        val pm = context.packageManager
        val flags = PackageManager.GET_SIGNING_CERTIFICATES
        val new = pm.getPackageArchiveInfo(file.path, flags) ?: throw problem(R.string.app_update_damaged)
        wrong(identity(pm.getPackageInfo(context.packageName, flags)), identity(new))?.let { throw problem(it) }
    }

    /** The replaced app's processes are killed: the phones shut down before that. */
    private fun stopPhones() {
        val end = System.currentTimeMillis() + STOP_MS
        val asked = HashSet<String>()
        while (true) {
            if (cancelled) throw Cancelled()
            val busy = VmClient.refresh().filter { it.state != VmState.STOPPED }
            if (busy.isEmpty()) return
            if (System.currentTimeMillis() > end) throw problem(R.string.app_update_phones_running)
            busy.mapNotNull { it.containerId }.filter(asked::add).forEach(VmClient::stop)
            Thread.sleep(300)
        }
    }

    private fun install(context: Context, file: File) {
        val installer = context.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        params.setAppPackageName(context.packageName)
        params.setSize(file.length())
        if (Build.VERSION.SDK_INT >= 31) params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED)
        val id = installer.createSession(params)
        try {
            installer.openSession(id).use { s ->
                s.openWrite("nestbox.apk", 0, file.length()).use { out ->
                    file.inputStream().use { it.copyTo(out, 1 shl 16) }
                    s.fsync(out)
                }
                // The installer adds its answer to the intent.
                val mutable = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
                val answer = PendingIntent.getBroadcast(
                    context, id, Intent(context, Answer::class.java), PendingIntent.FLAG_UPDATE_CURRENT or mutable,
                )
                withdraw = {
                    runCatching { installer.abandonSession(id) }
                    _question.value = null
                    _state.value = State.Idle
                }
                if (cancelled) throw Cancelled()
                s.commit(answer.intentSender)
            }
        } catch (e: Exception) {
            runCatching { installer.abandonSession(id) }
            throw e
        }
    }

    /** The installer's answers. After a success the old app is gone already. */
    class Answer : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
            when (val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
                PackageInstaller.STATUS_PENDING_USER_ACTION ->
                    @Suppress("DEPRECATION")
                    _question.value = intent.getParcelableExtra(Intent.EXTRA_INTENT)
                PackageInstaller.STATUS_SUCCESS, PackageInstaller.STATUS_FAILURE_ABORTED -> _state.value = State.Idle
                else -> if (_state.value is State.Installing) {
                    Log.e(Vm.TAG, "the update was not installed: $status $message")
                    _state.value = State.Failed(
                        if (status == PackageInstaller.STATUS_FAILURE_STORAGE) Updates.Reason.Resource(R.string.app_update_no_space)
                        else Updates.Reason.Text(message ?: status.toString()),
                    )
                }
            }
        }
    }
}
