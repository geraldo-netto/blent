package com.blent

import android.media.MediaCodec

/** Native adapters captured together when a decoder startup is admitted. */
internal data class DecoderOutputDriver(
    val thread: (Runnable) -> Thread,
    val policy: (MediaCodec, () -> Boolean, (Int) -> Unit) -> DecoderOutputPolicy,
)

internal fun defaultDecoderOutputDriver() = DecoderOutputDriver(
    ::decoderRenderThread, { codec, alive, _ -> PresentDecodedOutput(codec, alive = alive) })

internal fun videoPacingDriver(fps: Int, timing: FrameTiming, epoch: FrameTiming.Epoch) = DecoderOutputDriver(
    ::decoderRenderThread, { codec, alive, _ ->
        val clock = VideoPresentationClock(fps)
        PresentDecodedOutput(codec, { seq -> clock.releaseTime(timing.arrivalFor(seq, epoch), System.nanoTime()) }, alive)
    })

private fun decoderRenderThread(body: Runnable) = Thread(body, "blent-render").apply { priority = Thread.MAX_PRIORITY }

/** Both modes return each native output inside the original borrow. */
internal class PresentDecodedOutput(
    private val codec: MediaCodec,
    private val releaseTime: ((Int) -> Long?)? = null,
    private val alive: () -> Boolean,
) : DecoderOutputPolicy {
    override fun release(index: Int, sequence: Int): Int? {
        if (!alive()) return null
        val target = releaseTime?.invoke(sequence)
        if (target == null) codec.releaseOutputBuffer(index, true)
        else codec.releaseOutputBuffer(index, target)
        return sequence
    }
}
