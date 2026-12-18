package com.blent.camera;

import android.graphics.SurfaceTexture;
import android.opengl.*;
import android.os.Handler;
import android.util.Size;
import android.view.Surface;
import java.nio.*;
import java.util.concurrent.Semaphore;
import java.util.concurrent.TimeUnit;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;

import static android.opengl.EGL14.*;
import static android.opengl.GLES20.*;

/** One capture worker owns every EGL operation until CameraDevice.onClosed. */
public final class CameraScale implements AutoCloseable {
    private EGLDisplay display = EGL_NO_DISPLAY;
    private EGLContext context = EGL_NO_CONTEXT;
    private EGLSurface window = EGL_NO_SURFACE;
    private int texture, program;
    private int matrixLocation;
    private SurfaceTexture image;
    private Surface surface;

    public Surface input() { return surface; }
    private final float[] transform = new float[16];
    private final Semaphore frames = new Semaphore(0);
    private final Size output;
    private final FloatBuffer points = ByteBuffer.allocateDirect(32).order(ByteOrder.nativeOrder()).asFloatBuffer();

    private boolean initialized, current, closed;
    private RuntimeException retirementFailure;

    private CameraScale(Size output) {
        this.output = output;
    }

    public CameraScale(Surface encoder, Size input, Size output) {
        this(output);
        try {
            initialize(encoder, input);
        } catch (RuntimeException error) {
            try {
                close();
            } catch (RuntimeException retirement) {
                error.addSuppressed(retirement);
            }
            throw error;
        }
    }

    /** Register retirement before opening any native surface or context. */
    public static CameraScale openOwned(Surface encoder, Size input, Size output, Consumer<CameraScale> owner) {
        CameraScale scaler = new CameraScale(output);
        owner.accept(scaler);
        scaler.initialize(encoder, input);
        return scaler;
    }

    private void initialize(Surface encoder, Size input) {
        initEgl(encoder);
        initTexture(input);
        initProgram();
    }

    private static void check(boolean ok) {
        if (!ok) throw new IllegalStateException("EGL/GL error " + eglGetError() + "/" + glGetError());
    }
    private void initEgl(Surface encoder) {
        display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
        check(display != EGL_NO_DISPLAY);
        int[] count = new int[1];
        check(eglInitialize(display, count, 0, count, 0));
        initialized = true;
        EGLConfig[] configs = new EGLConfig[1];
        int[] attributes = {EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
            EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, 0x3142, 1, EGL_NONE};
        check(eglChooseConfig(display, attributes, 0, configs, 0, 1, count, 0) && count[0] == 1);
        context = eglCreateContext(display, configs[0], EGL_NO_CONTEXT, new int[]{EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE}, 0);
        window = eglCreateWindowSurface(display, configs[0], encoder, new int[]{EGL_NONE}, 0);
        check(eglMakeCurrent(display, window, window, context));
        current = true;
    }

    private void initTexture(Size input) {
        int[] ids = new int[1];
        glGenTextures(1, ids, 0);
        texture = ids[0];
        int target = GLES11Ext.GL_TEXTURE_EXTERNAL_OES;
        glBindTexture(target, texture);
        glTexParameteri(target, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(target, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameteri(target, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(target, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        image = new SurfaceTexture(texture);
        image.setDefaultBufferSize(input.getWidth(), input.getHeight());
        surface = new Surface(image);
    }

    private void attach(int type, String source) {
        int shader = glCreateShader(type);
        try {
            glShaderSource(shader, source);
            glCompileShader(shader);
            int[] ok = new int[1];
            glGetShaderiv(shader, GL_COMPILE_STATUS, ok, 0);
            if (ok[0] == 0) throw new IllegalStateException(glGetShaderInfoLog(shader));
            glAttachShader(program, shader);
        } finally { glDeleteShader(shader); }
    }

    private void initProgram() {
        program = glCreateProgram();
        attach(GL_VERTEX_SHADER, "attribute vec2 p;uniform mat4 m;varying vec2 uv;void main() { gl_Position=vec4(p,0.,1.); uv=(m*vec4(.5*p+.5,0.,1.)).xy; }");
        attach(GL_FRAGMENT_SHADER, "#extension GL_OES_EGL_image_external : require\nprecision mediump float;uniform samplerExternalOES tex;varying vec2 uv;void main(){gl_FragColor=texture2D(tex,uv);}");
        glLinkProgram(program);
        int[] ok = new int[1];
        glGetProgramiv(program, GL_LINK_STATUS, ok, 0);
        if (ok[0] == 0) throw new IllegalStateException(glGetProgramInfoLog(program));
        matrixLocation = glGetUniformLocation(program, "m");
        if (matrixLocation < 0) throw new IllegalStateException("Missing camera transform uniform");
        glUseProgram(program);
        points.put(new float[]{-1,-1,1,-1,-1,1,1,1}).position(0);
        int attribute = glGetAttribLocation(program, "p");
        glEnableVertexAttribArray(attribute);
        glVertexAttribPointer(attribute, 2, GL_FLOAT, false, 0, points);
        glUniform1i(glGetUniformLocation(program, "tex"), 0);
        glViewport(0, 0, output.getWidth(), output.getHeight());
        check(glGetError() == GL_NO_ERROR);
    }

    public void listen(Handler handler) {
        image.setOnFrameAvailableListener(ignored -> {
            if (frames.availablePermits() == 0) frames.release();
        }, handler);
    }
    public void draw() throws InterruptedException {
        if (!frames.tryAcquire(100, TimeUnit.MILLISECONDS)) return;
        image.updateTexImage();
        image.getTransformMatrix(transform);
        glUniformMatrix4fv(matrixLocation, 1, false, transform, 0);
        glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
        check(EGLExt.eglPresentationTimeANDROID(display, window, image.getTimestamp()));
        check(eglSwapBuffers(display, window));
    }
    @Override public void close() {
        if (retirementFailure != null) throw retirementFailure;
        if (closed) return;
        closed = true;
        Retirement retirement = new Retirement();
        releaseSurfaces(retirement);
        releaseEgl(retirement);
        retirementFailure = retirement.failure;
        if (retirementFailure != null) throw retirementFailure;
    }

    private void releaseSurfaces(Retirement retirement) {
        if (image != null) retirement.attempt(() -> image.setOnFrameAvailableListener(null));
        if (surface != null) retirement.attempt(surface::release);
        if (image != null) retirement.attempt(image::release);
        if (program != 0) retirement.attempt(() -> glDeleteProgram(program));
        if (texture != 0) retirement.attempt(() -> glDeleteTextures(1, new int[]{texture}, 0));
    }

    private void releaseEgl(Retirement retirement) {
        if (current) retirement.egl("eglMakeCurrent",
                () -> eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT));
        if (window != EGL_NO_SURFACE) retirement.egl("eglDestroySurface", () -> eglDestroySurface(display, window));
        if (context != EGL_NO_CONTEXT) retirement.egl("eglDestroyContext", () -> eglDestroyContext(display, context));
        if (initialized) retirement.egl("eglTerminate", () -> eglTerminate(display));
        retirement.egl("eglReleaseThread", EGL14::eglReleaseThread);
    }

    private static final class Retirement {
        RuntimeException failure;

        void attempt(Runnable operation) {
            try {
                operation.run();
            } catch (RuntimeException error) {
                if (failure == null) failure = error;
                else if (failure != error) failure.addSuppressed(error);
            }
        }

        void egl(String name, BooleanSupplier operation) {
            attempt(() -> {
                if (!operation.getAsBoolean()) {
                    throw new IllegalStateException(name + " failed: EGL error " + eglGetError());
                }
            });
        }
    }
}
