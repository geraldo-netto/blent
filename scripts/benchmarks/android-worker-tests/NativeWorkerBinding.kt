package com.blent

import android.content.ComponentName
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import android.os.SystemClock
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicReference

/** The disposable driver wraps the real binding callback and forwards the original unbind. */
internal class NativeWorkerBinding(
    context: Context,
    private val binder: (IBinder) -> IBinder,
    private val afterUnbind: () -> Unit,
) : ContextWrapper(context) {
    private class Binding(val original: ServiceConnection, val forwarding: ServiceConnection)
    private val owned = AtomicReference<Binding>()

    override fun getApplicationContext(): Context = this

    override fun bindService(intent: Intent, original: ServiceConnection, flags: Int): Boolean {
        val forwarding = object : ServiceConnection by original {
            override fun onServiceConnected(name: ComponentName?, service: IBinder?) =
                original.onServiceConnected(name, service?.let(binder))
        }
        val binding = Binding(original, forwarding)
        check(owned.compareAndSet(null, binding))
        return try {
            super.bindService(intent, forwarding, flags).also {
                if (!it) check(owned.compareAndSet(binding, null))
            }
        } catch (error: Exception) {
            owned.compareAndSet(binding, null)
            throw error
        }
    }

    override fun unbindService(connection: ServiceConnection) {
        val binding = checkNotNull(owned.get())
        check(binding.original === connection)
        super.unbindService(binding.forwarding)
        check(owned.compareAndSet(binding, null))
        afterUnbind()
    }
}

internal class NativeWorkerTimeline {
    private val events = JSONArray()

    @Synchronized fun mark(event: String) {
        events.put(JSONObject().put("event", event).put("ns", SystemClock.elapsedRealtimeNanos()))
    }

    @Synchronized fun report(): JSONArray = JSONArray(events.toString())
}
