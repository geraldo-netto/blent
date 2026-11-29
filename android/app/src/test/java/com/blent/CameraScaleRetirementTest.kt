package com.blent

import android.graphics.SurfaceTexture
import android.opengl.EGL14
import android.opengl.EGLContext
import android.opengl.EGLDisplay
import android.opengl.EGLSurface
import android.util.Size
import android.view.Surface
import com.blent.camera.CameraScale
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowEGL14

@Implements(EGL14::class)
class CameraEglRetirementShadow : ShadowEGL14() {
    companion object {
        val calls = mutableListOf<String>()
        var fail = false
        var failInitialize = false

        @JvmStatic @Implementation(methodName = "eglInitialize")
        fun initializeForTest(display: EGLDisplay, major: IntArray, majorOffset: Int, minor: IntArray, minorOffset: Int): Boolean =
            !failInitialize

        @JvmStatic @Implementation
        fun eglDestroySurface(display: EGLDisplay, surface: EGLSurface): Boolean {
            calls.add("surface")
            return !fail
        }

        @JvmStatic @Implementation
        fun eglDestroyContext(display: EGLDisplay, context: EGLContext): Boolean {
            calls.add("context")
            return true
        }

        @JvmStatic @Implementation
        fun eglTerminate(display: EGLDisplay): Boolean {
            calls.add("display")
            return true
        }

        @JvmStatic @Implementation
        fun eglReleaseThread(): Boolean {
            calls.add("thread")
            return true
        }
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [CameraEglRetirementShadow::class])
class CameraScaleRetirementTest {
    @Test fun t1972FailedEglRetirementKeepsEncoderAndItsInputSurface() = runBlocking {
        val attempt = CameraResources()
        val plan = CameraGeometry(CameraSize(640, 360), CameraSize(800, 450))
        val texture = SurfaceTexture(0)
        val surface = Surface(texture)
        val releases = mutableListOf<String>()
        CameraEglRetirementShadow.fail = true
        try {
            val render = runCatching {
                withCameraRenderResources(plan, attempt) { pipeline, encoder ->
                    encoder.own { releases.add("codec") }
                    encoder.own { releases.add("encoder input surface") }
                    val handler = android.os.Handler(android.os.Looper.getMainLooper())
                    assertNotNull(CameraCaptureSizes.scaler(plan, surface, handler, pipeline))
                }
            }.exceptionOrNull()
            assertTrue(render.toString(), render?.message?.contains("eglDestroySurface") == true)
            val retirement = runCatching { attempt.close() }.exceptionOrNull()
            assertEquals(render?.message, retirement?.message)
            assertSame(retirement, runCatching { attempt.close() }.exceptionOrNull())
            assertEquals(emptyList<String>(), releases)
        } finally { surface.release(); texture.release(); CameraEglRetirementShadow.fail = false }
    }

    @Test fun t1921FailedEglReleaseSurvivesRetirementAndPreventsRetry() = runBlocking {
        val original = CameraResources()
        val plan = CameraGeometry(CameraSize(640, 360), CameraSize(800, 450))
        val texture = SurfaceTexture(0)
        val encoder = Surface(texture)
        CameraEglRetirementShadow.fail = true
        CameraEglRetirementShadow.calls.clear()
        var attempts = 0
        try {
            val result = runCatching {
                CameraRecovery.run(original) { attempt ->
                    check(++attempts == 1) { "unexpected replacement" }
                    withCameraRenderResources<Nothing>(plan, attempt) { pipeline, _ ->
                        val handler = android.os.Handler(android.os.Looper.getMainLooper())
                        assertNotNull(CameraCaptureSizes.scaler(plan, encoder, handler, pipeline))
                        throw CameraTransportException("peer disconnected")
                    }
                }
            }.exceptionOrNull()
            assertTrue(result.toString(), result?.message?.contains("eglDestroySurface") == true)
            assertEquals(1, attempts)
            assertEquals(listOf("surface", "context", "display", "thread"), CameraEglRetirementShadow.calls)
            assertSame(result, runCatching { original.close() }.exceptionOrNull())
        } finally { encoder.release(); texture.release(); CameraEglRetirementShadow.fail = false }
    }

    @Test fun t1921AThrowingJavaReleaseStillAttemptsEveryEglStep() {
        val texture = SurfaceTexture(0)
        val encoder = Surface(texture)
        CameraEglRetirementShadow.calls.clear()
        CameraEglRetirementShadow.fail = true
        try {
            val scaler = CameraScale(encoder, Size(640, 360), Size(800, 450))
            val original = scaler.input()
            val throwing = object : Surface(texture) {
                override fun release() { super.release(); original.release(); error("surface release") }
            }
            org.robolectric.util.ReflectionHelpers.setField(scaler, "surface", throwing)
            val error = runCatching { scaler.close() }.exceptionOrNull()
            assertEquals("surface release", error?.message)
            assertTrue(error!!.suppressed.single().message!!.contains("eglDestroySurface"))
            assertSame(error, runCatching { scaler.close() }.exceptionOrNull())
            assertEquals(listOf("surface", "context", "display", "thread"), CameraEglRetirementShadow.calls)
        } finally { encoder.release(); texture.release(); CameraEglRetirementShadow.fail = false }
    }

    @Test fun t1921PartialInitializationStillReleasesThisThread() {
        val texture = SurfaceTexture(0)
        val encoder = Surface(texture)
        CameraEglRetirementShadow.failInitialize = true
        CameraEglRetirementShadow.calls.clear()
        try {
            assertThrows(IllegalStateException::class.java) {
                CameraScale(encoder, Size(640, 360), Size(800, 450))
            }
            assertEquals(listOf("thread"), CameraEglRetirementShadow.calls)
        } finally {
            CameraEglRetirementShadow.failInitialize = false
            encoder.release()
            texture.release()
        }
    }
}
