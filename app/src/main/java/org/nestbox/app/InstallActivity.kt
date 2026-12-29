package org.nestbox.app

import android.app.Activity
import android.app.AlertDialog
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.widget.ProgressBar
import kotlin.concurrent.thread

/**
 * "Open with Nestbox" and "Share to Nestbox" for APK files: installs the
 * app into the running guest (the one the user picks, if several run) and
 * says how it went. A dialog over whatever
 * the user was in.
 */
class InstallActivity : Activity() {
    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(AppLanguageStore.wrap(newBase))
    }

    /** The dialog on screen, replaced when another APK arrives. */
    private var dialog: AlertDialog? = null
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val uri = apkUri(intent)
        if (uri == null) {
            finish()
            return
        }
        start(uri)
    }

    /** Another APK opened while this one's dialog is still up. */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        apkUri(intent)?.let { start(it) }
    }

    /** With several virtual phones running (card P5), asks which one first. */
    private fun start(uri: Uri) {
        dialog?.dismiss()
        dialog = null
        thread(name = "nb-install-which") {
            val running = Vm.runningContainers(applicationContext)
            runOnUiThread {
                if (isFinishing) return@runOnUiThread
                if (running.size < 2) return@runOnUiThread install(uri, running.firstOrNull()?.id)
                dialog = AlertDialog.Builder(this)
                    .setTitle(getString(R.string.install_choose))
                    .setItems(running.map { it.name }.toTypedArray()) { _, i -> install(uri, running[i].id) }
                    .setOnCancelListener { finish() }
                    .show()
            }
        }
    }

    private fun install(uri: Uri, containerId: String?) {
        dialog?.dismiss()
        val progress = AlertDialog.Builder(this)
            .setTitle(getString(R.string.install_into_guest_title))
            .setView(ProgressBar(this).apply { isIndeterminate = true; setPadding(0, 32, 0, 32) })
            .setCancelable(false)
            .show()
        dialog = progress
        thread(name = "nb-install") {
            val outcome = ApkInstaller.install(AppLanguageStore.wrap(applicationContext), uri, containerId)
            runOnUiThread {
                progress.dismiss()
                // A newer request has taken over the screen.
                if (isFinishing || dialog !== progress) return@runOnUiThread
                val (title, message) = when (outcome) {
                    is ApkInstaller.Outcome.Installed ->
                        getString(R.string.install_result_installed) to getString(R.string.install_result_installed_message, outcome.label)
                    is ApkInstaller.Outcome.Failed -> getString(R.string.menu_install_failed_title) to outcome.reason
                }
                dialog = AlertDialog.Builder(this)
                    .setTitle(title)
                    .setMessage(message)
                    .setPositiveButton(android.R.string.ok) { _, _ -> finish() }
                    .setOnCancelListener { finish() }
                    .show()
            }
        }
    }

    private fun apkUri(intent: Intent): Uri? = when (intent.action) {
        Intent.ACTION_VIEW -> intent.data
        Intent.ACTION_SEND -> if (Build.VERSION.SDK_INT >= 33) {
            intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra(Intent.EXTRA_STREAM)
        }
        else -> null
    }
}
