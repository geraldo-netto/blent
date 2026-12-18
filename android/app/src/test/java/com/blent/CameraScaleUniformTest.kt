package com.blent

import android.graphics.SurfaceTexture
import android.opengl.EGLDisplay
import android.opengl.EGLExt
import android.opengl.EGLSurface
import android.opengl.GLES20
import android.util.Size
import android.view.Surface
import com.blent.camera.CameraScale
import java.util.concurrent.Semaphore
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowGLES20
import org.robolectric.util.ReflectionHelpers

@Implements(GLES20::class)
class CameraProgramShadow : ShadowGLES20() {
    companion object {
        val linked = mutableListOf<Int>()
        val matrixQueries = mutableListOf<Int>()
        val matrixUpdates = mutableListOf<Int>()
        val deleted = mutableListOf<Int>()
        var missingMatrix = false

        fun reset() {
            linked.clear()
            matrixQueries.clear()
            matrixUpdates.clear()
            deleted.clear()
            missingMatrix = false
        }

        @JvmStatic
        @Implementation(methodName = "glCreateProgram")
        fun createForTest(): Int = (301 + linked.size).also(linked::add)

        @JvmStatic
        @Implementation(methodName = "glGetUniformLocation")
        fun locationForTest(program: Int, name: String): Int {
            if (name != "m") return 0
            matrixQueries.add(program)
            return if (missingMatrix) -1 else program + 10
        }

        @JvmStatic
        @Implementation(methodName = "glUniformMatrix4fv")
        fun matrixForTest(location: Int, count: Int, transpose: Boolean, value: FloatArray, offset: Int) {
            assertEquals(1, count)
            assertFalse(transpose)
            assertEquals(0, offset)
            assertEquals(16, value.size)
            matrixUpdates.add(location)
        }

        @JvmStatic
        @Implementation(methodName = "glDeleteProgram")
        fun deleteForTest(program: Int) {
            deleted.add(program)
        }
    }
}

@Implements(EGLExt::class)
class CameraPresentationShadow {
    companion object {
        @JvmStatic
        @Implementation(methodName = "eglPresentationTimeANDROID")
        fun presentForTest(display: EGLDisplay, surface: EGLSurface, time: Long): Boolean = true
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [
    CameraEglRetirementShadow::class,
    CameraProgramShadow::class,
    CameraPresentationShadow::class,
])
class CameraScaleUniformTest {
    @Test fun t2417EachProgramResolvesItsMatrixOnceAcrossDraws() = withOutput { output ->
        repeat(2) {
            CameraScale(output, size, size).use { scaler ->
                val ready = ReflectionHelpers.getField<Semaphore>(scaler, "frames")
                repeat(2) {
                    ready.release()
                    scaler.draw()
                }
            }
        }
        assertEquals(listOf(301, 302), CameraProgramShadow.matrixQueries)
        assertEquals(listOf(311, 311, 312, 312), CameraProgramShadow.matrixUpdates)
        assertEquals(CameraProgramShadow.linked, CameraProgramShadow.deleted)
    }

    @Test fun t2417MissingTransformUniformRetiresItsUnusableProgram() = withOutput { output ->
        CameraProgramShadow.missingMatrix = true
        assertThrows(IllegalStateException::class.java) {
            CameraScale(output, size, size).close()
        }
        assertEquals(listOf(301), CameraProgramShadow.matrixQueries)
        assertEquals(listOf(301), CameraProgramShadow.deleted)
        assertTrue(CameraProgramShadow.matrixUpdates.isEmpty())
    }

    private val size = Size(64, 64)

    private fun withOutput(run: (Surface) -> Unit) {
        CameraProgramShadow.reset()
        val texture = SurfaceTexture(0)
        val output = Surface(texture)
        try {
            run(output)
        } finally {
            output.release()
            texture.release()
            CameraProgramShadow.reset()
        }
    }
}
