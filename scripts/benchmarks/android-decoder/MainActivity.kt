package com.blent.benchmark

import android.app.Activity
import android.os.Bundle
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowManager
import java.io.File
import org.json.JSONObject

/** Shell-only, separate application. Closing/backgrounding the activity ends
 * its test; the experiment never updates installed Blent preferences. */
class MainActivity : Activity(), SurfaceHolder.Callback {
    private companion object { val runs = ReplayRuns() }
    private val run = runs.open()
    private val runId: String? by lazy {
        if (intent.hasExtra("usb_port") || intent.hasExtra("rect")) null else {
            requireNotNull(intent.getStringExtra("run_id")).also { require(it.matches(Regex("[0-9a-f]{32}"))) }
        }
    }
    private val trialDirectory: File by lazy { runId?.let { File(filesDir, "replay-$it") } ?: filesDir }
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        window.attributes = window.attributes.apply { screenBrightness = 0.5f; preferredRefreshRate = 60f }
        setContentView(SurfaceView(this).apply { holder.addCallback(this@MainActivity) })
    }
    override fun surfaceCreated(holder: SurfaceHolder) {
        if (!intent.getBooleanExtra("run", false)) return
        val surface = holder.surface
        runs.offer(run) { Thread({ execute(surface) }, "decoder-bench-producer").start() }
    }
    private fun execute(surface: Surface) {
        val result = try {
            if (intent.hasExtra("usb_port")) UsbReplay(surface, run.active).run(intent.getIntExtra("usb_port", 0))
            else replay(surface)
        } catch (error: Exception) { JSONObject().put("error", error.stackTraceToString()) }
        val staged = stage(result)
        runOnUiThread {
            try {
                runs.retire(run) {
                    if (staged?.renameTo(File(trialDirectory, "result.json")) != true) {
                        android.util.Log.e("BlentDecoderBench", "Replay result publication failed")
                    }
                    finish()
                }
            } finally { staged?.delete() }
        }
    }

    private fun stage(result: JSONObject): File? {
        var file: File? = null
        return try {
            result.put("run_id", runId)
            result.put("metrics", com.blent.BenchMetrics.snapshot())
            result.put("display_hz", windowManager.defaultDisplay.refreshRate)
            File.createTempFile("replay-", ".json", trialDirectory).also {
                file = it
                it.writeText(result.toString(2))
            }
        } catch (error: Exception) {
            file?.delete()
            android.util.Log.e("BlentDecoderBench", "Replay result staging failed", error)
            null
        }
    }
    private fun replay(surface: Surface): JSONObject {
            val profile = intent.getStringExtra("profile") ?: "legacy"
            val seconds = intent.getIntExtra("seconds", 30).coerceIn(1, 600)
            val warmup = intent.getIntExtra("warmup", 5).coerceIn(0, 60)
            val rate = intent.getIntExtra("rate", 60).coerceIn(1, 90)
            val burst = intent.getIntExtra("burst", 1).coerceIn(1, 32)
            val selection = intent.getStringExtra("selection")?.let {
                JSONObject(String(android.util.Base64.decode(it, android.util.Base64.DEFAULT), Charsets.UTF_8))
            }
            return DecoderReplay(surface, profile, run.active, burst, selection).run(ReplayClip(File(trialDirectory, "stream.bin")), rate, seconds, warmup)
    }
    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {}
    override fun surfaceDestroyed(holder: SurfaceHolder) { runs.cancel(run) }
    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus && run.offered) runs.cancel(run)
    }
    override fun dispatchTouchEvent(event: android.view.MotionEvent): Boolean {
        if (event.actionMasked == android.view.MotionEvent.ACTION_DOWN) runs.cancel(run)
        return super.dispatchTouchEvent(event)
    }
    override fun onPause() { runs.cancel(run); super.onPause() }
}
