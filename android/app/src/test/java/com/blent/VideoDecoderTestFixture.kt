package com.blent

import android.view.Surface
import java.util.concurrent.atomic.AtomicLong
import org.robolectric.util.ReflectionHelpers

internal fun ensureTestSurfaceCodec(receiver: VideoReceiver, generation: Long): Boolean =
    ReflectionHelpers.callInstanceMethod(
        receiver,
        "ensureSurfaceCodec",
        ReflectionHelpers.ClassParameter.from(Long::class.javaPrimitiveType, generation),
    )

/** Prepare a running receiver without launching its network worker. */
internal fun prepareTestSurfaceCodec(receiver: VideoReceiver, surface: Surface): Long {
    ReflectionHelpers.setField(receiver, "isRunning", true)
    receiver.setNativeSurface(surface)
    return ReflectionHelpers.getField<AtomicLong>(receiver, "sessionGeneration").get()
}
