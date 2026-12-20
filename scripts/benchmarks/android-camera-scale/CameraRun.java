package com.blent.scaletrial;

import android.hardware.camera2.*;
import android.os.*;
import android.util.Range;
import android.view.Surface;
import java.util.Collections;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;

final class CameraRun implements AutoCloseable {
    private final HandlerThread thread = new HandlerThread("camera-callback");
    final Handler handler;
    final AtomicInteger captures = new AtomicInteger();
    private final CompletableFuture<CameraDevice> opened = new CompletableFuture<>();
    private final CompletableFuture<Void> cameraClosed = new CompletableFuture<>();
    private final CompletableFuture<CameraCaptureSession> configured = new CompletableFuture<>();
    private final CompletableFuture<Void> sessionClosed = new CompletableFuture<>();
    private final Surface target;
    private CameraDevice device;
    private CameraCaptureSession session;

    CameraRun(CameraManager manager, String id, Surface target, boolean burst) throws Exception {
        this.target = target;
        thread.start();
        handler = new Handler(thread.getLooper());
        try {
            manager.openCamera(id, callbacks(), handler);
            device = opened.get();
            if (burst) device.createConstrainedHighSpeedCaptureSession(
                Collections.singletonList(target), sessionCallbacks(), handler);
            else device.createCaptureSession(Collections.singletonList(target), sessionCallbacks(), handler);
            session = configured.get();
        } catch (Exception error) {
            close();
            throw error;
        }
    }

    private CameraDevice.StateCallback callbacks() {
        return new CameraDevice.StateCallback() {
            public void onOpened(CameraDevice camera) { opened.complete(camera); }
            public void onDisconnected(CameraDevice camera) { failed(camera, "Camera disconnected"); }
            public void onError(CameraDevice camera, int code) { failed(camera, "Camera error " + code); }
            public void onClosed(CameraDevice camera) { cameraClosed.complete(null); }
        };
    }

    private void failed(CameraDevice camera, String message) {
        camera.close();
        cameraClosed.thenRun(() -> opened.completeExceptionally(new IllegalStateException(message)));
        configured.completeExceptionally(new IllegalStateException(message));
    }

    private CameraCaptureSession.StateCallback sessionCallbacks() {
        return new CameraCaptureSession.StateCallback() {
            public void onConfigured(CameraCaptureSession value) { configured.complete(value); }
            public void onConfigureFailed(CameraCaptureSession value) {
                value.close();
                sessionClosed.thenRun(() -> configured.completeExceptionally(new IllegalStateException("Session configuration failed")));
            }
            public void onClosed(CameraCaptureSession value) { sessionClosed.complete(null); }
        };
    }

    void start(CameraCharacteristics caps, int rate) throws Exception {
        CaptureRequest.Builder request = device.createCaptureRequest(CameraDevice.TEMPLATE_RECORD);
        request.addTarget(target);
        CameraCaptureSession.CaptureCallback counter = new CameraCaptureSession.CaptureCallback() {
            @Override public void onCaptureCompleted(CameraCaptureSession s, CaptureRequest r, TotalCaptureResult result) {
                captures.incrementAndGet();
            }
        };
        if (session instanceof CameraConstrainedHighSpeedCaptureSession) {
            CameraConstrainedHighSpeedCaptureSession fast = (CameraConstrainedHighSpeedCaptureSession) session;
            request.set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, new Range<>(120,120));
            fast.setRepeatingBurst(fast.createHighSpeedRequestList(request.build()), counter, handler);
            return;
        }
        Range<Integer> selected = null;
        for (Range<Integer> range : caps.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)) {
            if (range.contains(rate) && (selected == null || range.getLower() > selected.getLower())) selected = range;
        }
        if (selected == null) throw new IllegalArgumentException(rate + " fps unavailable");
        request.set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, selected);
        session.setRepeatingRequest(request.build(), counter, handler);
    }

    @Override public void close() throws Exception {
        if (session != null) {
            session.close();
        }
        if (device != null) {
            device.close();
            cameraClosed.get();
        }
        // Device onClosed fences all capture sessions, including suppressed session callbacks.
        thread.quitSafely();
        thread.join();
    }
}
