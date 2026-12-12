package com.blent.benchmark

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import org.json.JSONObject
import java.io.File
import java.util.concurrent.ConcurrentHashMap

abstract class BenchmarkReceiverBase : BroadcastReceiver() {
    companion object { private val active = ConcurrentHashMap.newKeySet<Class<*>>() }

    protected abstract val resultFile: String
    protected open val workerName: String? = null
    protected abstract fun result(context: Context, intent: Intent): JSONObject
    protected open fun outputFile(intent: Intent): String = resultFile

    override fun onReceive(context: Context, intent: Intent) {
        if (!active.add(javaClass)) return
        val completion = goAsync()
        val work = Runnable {
            try {
                result(context, intent).put("run_id", intent.getStringExtra("run_id"))
                    .also { File(context.filesDir, outputFile(intent)).writeText(it.toString(2)) }
            } finally { active.remove(javaClass); completion.finish() }
        }
        val name = workerName
        if (name == null) Thread(work).start() else Thread(work, name).start()
    }
}
