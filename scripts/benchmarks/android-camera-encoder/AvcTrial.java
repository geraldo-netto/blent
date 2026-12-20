package com.blent.benchmark;

import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.media.MediaFormat;
import android.opengl.*;
import android.view.Surface;
import java.io.FileOutputStream;
import java.nio.ByteBuffer;
import java.util.Arrays;
import java.util.concurrent.TimeUnit;
import static android.opengl.EGL14.*;
import static android.opengl.GLES20.*;

/** T2759. Offscreen synthetic input only. Never opens a camera or a display window. */
public final class AvcTrial {
    static final int W = 1280, H = 720;
    static final String AVC = "video/avc";
    final int fps, frames;
    final long[] submitted, delay;
    int count, late;
    long start, bytes;
    final MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
    FileOutputStream clip;

    AvcTrial(int rate, int seconds) {
        if ((rate != 30 && rate != 60) || seconds < 1 || seconds > 600)
            throw new IllegalArgumentException("Expected 30/60 FPS and 1..600 seconds");
        fps = rate;
        frames = rate * seconds;
        submitted = new long[frames];
        delay = new long[frames];
    }

    MediaFormat format() {
        MediaFormat f = MediaFormat.createVideoFormat(AVC, W, H);
        f.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface);
        f.setInteger(MediaFormat.KEY_BIT_RATE, 3000000);
        f.setInteger(MediaFormat.KEY_FRAME_RATE, fps);
        f.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1);
        f.setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline);
        return f;
    }

    MediaCodec encoder() throws Exception {
        for (MediaCodecInfo item : new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos()) {
            if (!item.isEncoder() || !item.isHardwareAccelerated()) continue;
            if (!Arrays.asList(item.getSupportedTypes()).contains(AVC)) continue;
            MediaCodecInfo.CodecCapabilities caps = item.getCapabilitiesForType(AVC);
            boolean supported = caps.getVideoCapabilities().areSizeAndRateSupported(W, H, fps);
            System.out.println("codec " + item.getName() + " rate=" + fps + " supported=" + supported);
            if (supported && caps.isFormatSupported(format()))
                return MediaCodec.createByCodecName(item.getName());
        }
        throw new IllegalArgumentException("Hardware encoder declined profile");
    }

    static final class Pattern implements AutoCloseable {
        EGLDisplay display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
        EGLContext context = EGL_NO_CONTEXT;
        EGLSurface output = EGL_NO_SURFACE;
        void open(Surface surface) {
            require(eglInitialize(display, null, 0, null, 0));
            int[] attributes = {EGL_RED_SIZE,8,EGL_GREEN_SIZE,8,EGL_BLUE_SIZE,8,
                EGL_RENDERABLE_TYPE,EGL_OPENGL_ES2_BIT,EGL_SURFACE_TYPE,EGL_WINDOW_BIT,
                0x3142,1,EGL_NONE};
            EGLConfig[] config = new EGLConfig[1];
            int[] matches = new int[1];
            require(eglChooseConfig(display, attributes, 0, config, 0, 1, matches, 0) && matches[0] > 0);
            context = eglCreateContext(display, config[0], EGL_NO_CONTEXT,
                new int[]{EGL_CONTEXT_CLIENT_VERSION,2,EGL_NONE}, 0);
            output = eglCreateWindowSurface(display, config[0], surface, new int[]{EGL_NONE}, 0);
            require(eglMakeCurrent(display, output, output, context));
            glEnable(GL_SCISSOR_TEST);
        }
        void require(boolean ok) {
            if (!ok) throw new IllegalStateException("EGL error " + eglGetError());
        }
        void paint(int x, int w, int value) {
            glScissor(x, 0, w, H);
            float gray = value / 255f;
            glClearColor(gray, gray, gray, 1);
            glClear(GL_COLOR_BUFFER_BIT);
        }
        void draw(int index, long time) {
            for (int i=0; i<8; i++) paint(i*160,160,20+i*30);
            paint((index*16) % 1248, 32, 255);
            require(EGLExt.eglPresentationTimeANDROID(display, output, time));
            require(eglSwapBuffers(display, output));
        }
        public void close() {
            eglMakeCurrent(display,EGL_NO_SURFACE,EGL_NO_SURFACE,EGL_NO_CONTEXT);
            if (output != EGL_NO_SURFACE) eglDestroySurface(display,output);
            if (context != EGL_NO_CONTEXT) eglDestroyContext(display,context);
            eglTerminate(display);
        }
    }

    void observe(MediaCodec codec, int output) throws Exception {
        boolean config = (info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0;
        if (info.size == 0) return;
        if (count < fps * 2) {
            ByteBuffer data = codec.getOutputBuffer(output);
            while (data.hasRemaining()) clip.getChannel().write(data);
        }
        if (config) return;
        int n = (int)Math.round((info.presentationTimeUs - 1000000) * fps / 1e6);
        if (n < 0 || n >= frames || submitted[n] <= 0) throw new IllegalStateException("Invalid or duplicate PTS " + info.presentationTimeUs);
        delay[count++] = (System.nanoTime() - submitted[n]) / 1000;
        submitted[n] = 0;
        bytes += info.size;
    }

    boolean drain(MediaCodec codec, int wait) throws Exception {
        int output = codec.dequeueOutputBuffer(info, wait);
        while (output >= 0) {
            try { observe(codec, output); }
            finally { codec.releaseOutputBuffer(output, false); }
            if ((info.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) return true;
            output = codec.dequeueOutputBuffer(info, 0);
        }
        return false;
    }

    void run(MediaCodec codec, Pattern pattern) throws Exception {
        start = System.nanoTime();
        long interval = 1000000000L / fps;
        for (int i=0; i<frames; i++) {
            long t = i * 1000000000L / fps;
            drain(codec, 0);
            TimeUnit.NANOSECONDS.sleep(start+t-System.nanoTime());
            submitted[i] = System.nanoTime();
            if (submitted[i] > start+t+interval) late++;
            pattern.draw(i, 1000000000L+t);
            if ((i+1) % (fps*10) == 0) System.out.println("progress "+(i+1)+" "+count+" "+late+" "+(System.nanoTime()-start));
        }
        codec.signalEndOfInputStream();
        long deadline = System.nanoTime()+5000000000L;
        while (!drain(codec, 10000)) {
            if (System.nanoTime()>deadline) throw new IllegalStateException("EOS timeout");
        }
        long elapsed = System.nanoTime()-start;
        if (count == 0) throw new IllegalStateException("No encoded output");
        Arrays.sort(delay,0,count);
        System.out.println("result fps="+fps+" sent="+frames+" encoded="+count+" late="+late+
            " elapsed_ns="+elapsed+" bytes="+bytes+" p50_us="+delay[count/2]+" p95_us="+delay[count*95/100]);
    }

    static final class Refusal extends Exception {
        Refusal(Exception cause) { super(cause); }
    }

    MediaCodec configure(boolean refuse) throws Exception {
        MediaCodec codec;
        try { codec = encoder(); }
        catch (IllegalArgumentException ex) { throw new Refusal(ex); }
        try {
            if (refuse) throw new IllegalArgumentException("Injected 60 FPS refusal");
            codec.configure(format(), null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
            return codec;
        } catch (IllegalArgumentException | MediaCodec.CodecException ex) {
            codec.release();
            throw new Refusal(ex);
        } catch (RuntimeException ex) {
            codec.release();
            throw ex;
        }
    }

    void trial(String path, boolean refuse) throws Exception {
        MediaCodec codec = configure(refuse);
        try {
            Surface surface = codec.createInputSurface();
            try (Pattern pattern = new Pattern(); FileOutputStream file = new FileOutputStream(path)) {
                clip = file;
                pattern.open(surface);
                codec.start();
                try { run(codec,pattern); }
                finally { codec.stop(); }
            } finally { surface.release(); }
        } finally { codec.release(); }
    }

    public static void main(String[] args) {
        try {
            int rate = Integer.parseInt(args[0]), seconds = Integer.parseInt(args[1]);
            boolean inject = args.length == 4 && args[3].equals("refuse60");
            try {
                new AvcTrial(rate, seconds).trial(args[2], rate == 60 && inject);
            } catch (Refusal ex) {
                if (rate != 60) throw ex;
                System.out.println("fallback 60 -> 30 " + ex.getCause());
                new AvcTrial(30, seconds).trial(args[2], false);
            }
            System.exit(0);
        } catch (Throwable error) {
            error.printStackTrace();
            System.exit(1);
        }
    }
}
