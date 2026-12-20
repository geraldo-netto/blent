package com.blent.scaletrial;

import com.blent.camera.CameraScale;

import android.media.*;
import android.os.*;
import android.util.Size;
import android.view.Surface;
import org.json.*;

final class TrialEncoder implements AutoCloseable {
    private final MediaCodec codec;
    private boolean started;
    Surface surface;
    java.io.OutputStream live;
    private long offset;
    private final JSONArray ends = new JSONArray();

    TrialEncoder(Size size, JSONObject report, int rate) throws Exception {
        MediaFormat format = MediaFormat.createVideoFormat("video/avc", size.getWidth(), size.getHeight());
        format.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface);
        format.setInteger(MediaFormat.KEY_BIT_RATE, rate == 15 ? 1500000 : 3000000);
        format.setInteger(MediaFormat.KEY_FRAME_RATE, rate);
        if (rate != 30) format.setFloat(MediaFormat.KEY_MAX_FPS_TO_ENCODER, (float)rate);
        format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1);
        format.setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline);
        codec = MediaCodec.createEncoderByType("video/avc");
        try {
            MediaCodecInfo info = codec.getCodecInfo();
            MediaCodecInfo.VideoCapabilities caps = info.getCapabilitiesForType("video/avc").getVideoCapabilities();
            report.put("codec", info.getName()).put("hardware", info.isHardwareAccelerated())
                .put("width_alignment", caps.getWidthAlignment()).put("height_alignment", caps.getHeightAlignment());
            if (!caps.areSizeAndRateSupported(size.getWidth(), size.getHeight(), rate))
                throw new IllegalArgumentException("Encoder does not advertise requested size/rate");
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
            surface = codec.createInputSurface();
            codec.start();
            started = true;
        } catch (Exception error) { close(); throw error; }
    }

    private static int pss() {
        Debug.MemoryInfo info = new Debug.MemoryInfo();
        Debug.getMemoryInfo(info);
        return info.getTotalPss();
    }

    private static boolean isFrame(MediaCodec.BufferInfo info) {
        return info.size > 0 && (info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0;
    }

    private void collect(MediaCodec.BufferInfo info, JSONArray times, JSONArray pts, JSONArray sizes) throws Exception {
        offset += info.size;
        if (!isFrame(info)) return;
        if (live != null) ends.put(offset);
        if (times.length() >= 4096) throw new IllegalStateException("Exceeded frame observation capacity");
        times.put(SystemClock.elapsedRealtimeNanos());
        pts.put(info.presentationTimeUs);
        sizes.put(info.size);
    }

    private void drain(MediaCodec.BufferInfo info, int wait, JSONArray times, JSONArray pts,
                       JSONArray sizes, JSONObject report) throws Exception {
        int index = codec.dequeueOutputBuffer(info, wait);
        while (index >= 0) {
            try {
                collect(info, times, pts, sizes);
                if (live != null) writeBytes(codec.getOutputBuffer(index), live);
            }
            finally { codec.releaseOutputBuffer(index, false); }
            index = codec.dequeueOutputBuffer(info, 0);
        }
        if (index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
            MediaFormat format = codec.getOutputFormat();
            report.put("coded_width", format.getInteger(MediaFormat.KEY_WIDTH));
            report.put("coded_height", format.getInteger(MediaFormat.KEY_HEIGHT));
        }
    }

    private static void writeBytes(java.nio.ByteBuffer data, java.io.OutputStream stream) throws java.io.IOException {
        byte[] chunk = new byte[8192];
        while (data.hasRemaining()) {
            int n = Math.min(chunk.length, data.remaining());
            data.get(chunk, 0, n);
            stream.write(chunk, 0, n);
        }
    }

    // Generated pattern path only.
    int writePattern(java.io.OutputStream stream, boolean finish) throws Exception {
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        if (finish) codec.signalEndOfInputStream();
        int count = 0;
        while (true) {
            int index = codec.dequeueOutputBuffer(info, finish ? 10000 : 0);
            if (index < 0) {
                if (finish || index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) continue;
                return count;
            }
            try {
                writeBytes(codec.getOutputBuffer(index), stream);
                if (isFrame(info)) count++;
            } finally { codec.releaseOutputBuffer(index, false); }
            if ((info.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) return count;
        }
    }

    void observe(CameraRun run, CameraScale gl, int seconds, int delay, JSONObject report) throws Exception {
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        JSONArray times = new JSONArray(), pts = new JSONArray(), sizes = new JSONArray();
        long start = SystemClock.elapsedRealtimeNanos();
        long cpu = android.os.Process.getElapsedCpuTime();
        report.put("pss_start_kib", pss()).put("mono_start_ns", System.nanoTime()).put("boot_start_ns", start);
        long duration = seconds * 1000000000L;
        while (SystemClock.elapsedRealtimeNanos() - start < duration) {
            if (gl != null) gl.draw();
            if (delay > 0) SystemClock.sleep(delay);
            drain(info, gl == null ? 10000 : 0, times, pts, sizes, report);
        }
        report.put("cpu_ms", android.os.Process.getElapsedCpuTime() - cpu).put("pss_end_kib", pss())
            .put("duration_s", seconds).put("capture_results", run.captures.get()).put("received_ns", times)
            .put("pts_us", pts).put("encoded_bytes", sizes);
        report.put("distinct_pts", distinct(pts));
        if (live != null) report.put("ends", ends);
        if (times.length() == 0) throw new IllegalStateException("No encoded camera frames");
    }

    private static int distinct(JSONArray pts) throws JSONException {
        java.util.Set<Long> distinct = new java.util.HashSet<>();
        for (int i=0; i<pts.length(); i++) distinct.add(pts.getLong(i));
        return distinct.size();
    }

    @Override public void close() {
        try { if (started) codec.stop(); }
        finally { try { codec.release(); } finally { if (surface != null) surface.release(); } }
    }
}
