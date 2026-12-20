package com.blent.scaletrial;

import com.blent.camera.CameraScale;

import android.app.*;
import android.content.*;
import android.hardware.camera2.*;
import android.media.*;
import android.os.*;
import android.util.Size;
import android.system.Os;
import android.system.OsConstants;
import android.view.Surface;
import java.io.*;
import java.util.*;
import org.json.*;

// A separate camera-only foreground service. Sole worker owns one finite observation.
public final class ScaleTrial extends Service {
    private boolean active;
    private int latestStart;

    @Override public android.os.IBinder onBind(Intent request) { return null; }

    @Override public int onStartCommand(Intent intent, int flags, int id) {
        NotificationManager notifications = getSystemService(NotificationManager.class);
        notifications.createNotificationChannel(new NotificationChannel("trial", "Camera measurements",
            NotificationManager.IMPORTANCE_LOW));
        startForeground(1, new Notification.Builder(this, "trial")
            .setSmallIcon(android.R.drawable.ic_menu_camera).setContentTitle("Measuring camera scaling").build());
        latestStart = id;
        if (active) return START_NOT_STICKY;
        active = true;
        new Thread(() -> runCase(intent), "camera-scale-trial").start();
        return START_NOT_STICKY;
    }

    private void runCase(Intent intent) {
        JSONObject report = new JSONObject();
        try {
            measure(intent, report);
        } catch (Exception e) {
            try { report.put("error", android.util.Log.getStackTraceString(e)); }
            catch (JSONException impossible) { throw new AssertionError(impossible); }
        } finally {
            try (FileOutputStream out = openFileOutput("result.tmp", MODE_PRIVATE)) {
                out.write(report.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8));
            } catch (IOException e) { android.util.Log.e("ScaleTrial", "write result", e); }
            if (!new File(getFilesDir(), "result.tmp").renameTo(new File(getFilesDir(), "result.json")))
                android.util.Log.e("ScaleTrial", "publish result failed");
            new Handler(getMainLooper()).post(() -> { active = false; stopSelfResult(latestStart); });
        }
    }

    private static void checkGeometry(Size input, Size output, boolean scale, CameraCharacteristics characteristics,
                                      JSONObject report) throws JSONException {
        android.hardware.camera2.params.StreamConfigurationMap map =
            characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
        Class<?> type = scale ? android.graphics.SurfaceTexture.class : MediaCodec.class;
        report.put("input", input).put("output", output).put("scale", scale)
            .put("sensor_orientation", characteristics.get(CameraCharacteristics.SENSOR_ORIENTATION))
            .put("clock_source", characteristics.get(CameraCharacteristics.SENSOR_INFO_TIMESTAMP_SOURCE));
        JSONArray supported = new JSONArray();
        for (Size candidate : map.getOutputSizes(type)) supported.put(candidate.toString());
        report.put("camera_input_sizes", supported);
        if (!Arrays.asList(map.getOutputSizes(type)).contains(input))
            throw new IllegalArgumentException("Camera input size unavailable");
        if (!scale && !input.equals(output)) throw new IllegalArgumentException("Direct sizes must match");
        if ((long)input.getWidth() * output.getHeight() != (long)input.getHeight() * output.getWidth())
            throw new IllegalArgumentException("Trial requires matching aspect ratios");
    }

    // T2754. Never create or truncate a file. Only a waiting private FIFO reader may receive video.
    private ParcelFileDescriptor livePipe(Intent intent) throws Exception {
        if (!intent.getBooleanExtra("live", false)) return null;
        File pipe = new File(getFilesDir(), caseId(intent.getStringExtra("case")));
        FileDescriptor fd = Os.open(pipe.getPath(), OsConstants.O_WRONLY | OsConstants.O_NOFOLLOW
            | OsConstants.O_NONBLOCK | OsConstants.O_CLOEXEC, 0);
        try {
            if (!OsConstants.S_ISFIFO(Os.fstat(fd).st_mode)) throw new IOException("Expected private FIFO");
            Os.fcntlInt(fd, OsConstants.F_SETFL, 0);
            return ParcelFileDescriptor.dup(fd);
        } finally { Os.close(fd); }
    }

    private static int liveRate(Intent intent, boolean burst, boolean pattern) {
        if (!intent.hasExtra("rate")) return burst ? 60 : 30;
        if (burst || pattern || !intent.getBooleanExtra("live", false))
            throw new IllegalArgumentException("Only regular live sessions accept a rate");
        int rate = intent.getIntExtra("rate", 0);
        if (rate != 15 && rate != 30) throw new IllegalArgumentException("Expected 15 or 30 FPS");
        return rate;
    }

    private void measure(Intent intent, JSONObject report) throws Exception {
        report.put("case", intent.getStringExtra("case"));
        String camera = intent.getStringExtra("camera");
        Size input = Size.parseSize(intent.getStringExtra("input"));
        Size output = Size.parseSize(intent.getStringExtra("output"));
        boolean scale = intent.getBooleanExtra("scale", false);
        boolean pattern = intent.getBooleanExtra("pattern", false);
        validatePatternTiming(intent, pattern);
        int seconds = intent.getIntExtra("seconds", 8);
        if (seconds < 2 || seconds > 60) throw new IllegalArgumentException("Duration must be 2..60 s");
        CameraManager manager = getSystemService(CameraManager.class);
        CameraCharacteristics characteristics = manager.getCameraCharacteristics(camera);
        report.put("camera", camera);
        checkGeometry(input, output, scale, characteristics, report);
        report.put("thermal_start", getSystemService(PowerManager.class).getCurrentThermalStatus());
        int delay = intent.getIntExtra("render_delay_ms", 0);
        if (delay < 0 || delay > 100) throw new IllegalArgumentException("Invalid render delay");
        if (!pattern) report.put("render_delay_ms", delay);
        boolean burst = intent.getBooleanExtra("burst", false);
        if (burst) requireBurst(characteristics, input, pattern, scale);
        report.put("burst", burst);
        int rate = liveRate(intent, burst, pattern);
        report.put("rate", rate);
        try (TrialEncoder encoder = new TrialEncoder(output, report, rate)) {
            if (pattern) {
                writePattern(encoder, input, output, report);
                return;
            }
            try (ParcelFileDescriptor pipe = livePipe(intent)) {
                if (pipe != null) encoder.live = new FileOutputStream(pipe.getFileDescriptor());
                observeCamera(manager, camera, input, output, scale, characteristics, encoder, seconds, delay, report);
            }
        }
        report.put("thermal_end", getSystemService(PowerManager.class).getCurrentThermalStatus());
        report.put("retired", true);
    }

    private static void requireBurst(CameraCharacteristics caps, Size input,
                                     boolean pattern, boolean scale) {
        if (pattern || scale) throw new IllegalArgumentException("High speed requires direct camera input");
        android.hardware.camera2.params.StreamConfigurationMap map =
            caps.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
        if (!Arrays.asList(map.getHighSpeedVideoSizes()).contains(input))
            throw new IllegalArgumentException("Lens lacks requested high speed size");
        if (!Arrays.asList(map.getHighSpeedVideoFpsRangesFor(input)).contains(new android.util.Range<>(120,120)))
            throw new IllegalArgumentException("Lens lacks fixed 120 FPS at this size");
    }

    private void writePattern(TrialEncoder encoder, Size input, Size output, JSONObject report) throws Exception {
        String name = "pattern-" + caseId(report.getString("case")) + ".h264";
        java.security.MessageDigest digest = java.security.MessageDigest.getInstance("SHA-256");
        report.put("recording", name);
        report.put("pattern_frames", Pattern.write(encoder, input, output, getFilesDir(), name, digest));
        StringBuilder hex = new StringBuilder();
        for (byte value : digest.digest()) hex.append(String.format(Locale.ROOT, "%02x", value));
        report.put("recording_sha256", hex.toString());
        report.put("retired", true);
    }

    // Only a canonical UUID may name a private recording file.
    private static String caseId(String value) {
        if (value == null || !UUID.fromString(value).toString().equals(value))
            throw new IllegalArgumentException("Case must be a canonical UUID");
        return value;
    }

    private static void validatePatternTiming(Intent intent, boolean pattern) {
        if (pattern && (intent.hasExtra("seconds") || intent.hasExtra("render_delay_ms")))
            throw new IllegalArgumentException("Use duration and render delay only for camera trials");
        // Pattern.write always renders through CameraScale; never label it direct (T1951).
        if (pattern && !intent.getBooleanExtra("scale", false))
            throw new IllegalArgumentException("Generated patterns require the scaled path");
    }

    private static void observeCamera(CameraManager manager, String camera, Size input, Size output, boolean scale,
                                      CameraCharacteristics characteristics, TrialEncoder encoder, int seconds,
                                      int delay, JSONObject report) throws Exception {
            try (CameraScale gl = scale ? new CameraScale(encoder.surface, input, output) : null;
                 CameraRun run = new CameraRun(manager, camera, gl == null ? encoder.surface : gl.input(), report.getBoolean("burst"))) {
                if (gl != null) gl.listen(run.handler);
                run.start(characteristics, report.getInt("rate"));
                encoder.observe(run, gl, seconds, delay, report);
            }
    }

}
