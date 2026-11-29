package com.blent.camera;

import android.graphics.SurfaceTexture;
import android.opengl.*;
import android.os.Handler;
import android.util.Size;
import android.view.Surface;
import java.nio.*;
import java.util.concurrent.Semaphore;
import java.util.concurrent.TimeUnit;

import static android.opengl.EGL14.*;
import static android.opengl.GLES20.*;

/** One capture worker owns every EGL operation until CameraDevice.onClosed. */
public final class CameraScale implements AutoCloseable {
    private final EGLDisplay display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    private EGLContext context = EGL_NO_CONTEXT;
    private EGLSurface window = EGL_NO_SURFACE;
    private int texture, program;
    private SurfaceTexture image;
    private Surface surface;

    public Surface input() { return surface; }
    private final float[] transform = new float[16];
    private final Semaphore frames = new Semaphore(0);
    private final Size output;
    private final FloatBuffer points = ByteBuffer.allocateDirect(32).order(ByteOrder.nativeOrder()).asFloatBuffer();

    public CameraScale(Surface encoder, Size input, Size output) {
        this.output = output;
        try {
            initEgl(encoder);
            initTexture(input);
            initProgram();
        } catch (RuntimeException error) { close(); throw error; }
    }

    private static void check(boolean ok) {
        if (!ok) throw new IllegalStateException("EGL/GL error " + eglGetError() + "/" + glGetError());
    }
    private void initEgl(Surface encoder) {
        int[] count = new int[1];
        check(eglInitialize(display, count, 0, count, 0));
        EGLConfig[] configs = new EGLConfig[1];
        int[] attributes = {EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
            EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, 0x3142, 1, EGL_NONE};
        check(eglChooseConfig(display, attributes, 0, configs, 0, 1, count, 0) && count[0] == 1);
        context = eglCreateContext(display, configs[0], EGL_NO_CONTEXT, new int[]{EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE}, 0);
        window = eglCreateWindowSurface(display, configs[0], encoder, new int[]{EGL_NONE}, 0);
        check(eglMakeCurrent(display, window, window, context));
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
        glUniformMatrix4fv(glGetUniformLocation(program, "m"), 1, false, transform, 0);
        glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
        check(EGLExt.eglPresentationTimeANDROID(display, window, image.getTimestamp()));
        check(eglSwapBuffers(display, window));
    }
    @Override public void close() {
        if (image != null) image.setOnFrameAvailableListener(null);
        if (surface != null) surface.release();
        if (image != null) image.release();
        if (program != 0) glDeleteProgram(program);
        if (texture != 0) glDeleteTextures(1, new int[]{texture}, 0);
        eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
        if (window != EGL_NO_SURFACE) eglDestroySurface(display, window);
        if (context != EGL_NO_CONTEXT) eglDestroyContext(display, context);
        eglTerminate(display);
        eglReleaseThread();
    }
}
