package com.blent.scaletrial;

import com.blent.camera.CameraScale;

import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.os.Handler;
import android.os.Looper;
import android.util.Size;
import java.io.BufferedOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.security.DigestOutputStream;
import java.security.MessageDigest;

final class Pattern {
    // Four different gray quadrants establish both axes. A moving stripe tests frame order.
    private static void paint(Canvas canvas, int frame) {
        int width = canvas.getWidth(), height = canvas.getHeight();
        Paint paint = new Paint();
        for (int quadrant = 0; quadrant < 4; quadrant++) {
            int intensity = 32 + 60 * quadrant;
            paint.setColor(Color.rgb(intensity, intensity, intensity));
            int left = quadrant % 2 * width / 2, top = quadrant / 2 * height / 2;
            canvas.drawRect(left, top, left + width / 2, top + height / 2, paint);
        }
        paint.setColor(Color.WHITE);
        int x = width * (frame + 1) / 32;
        canvas.drawRect(x, height / 3, x + width / 32, 2 * height / 3, paint);
    }

    // Each case owns its own clip; the observer verifies name and digest (T1950).
    static int write(TrialEncoder encoder, Size input, Size output, File directory, String name,
                     MessageDigest digest) throws Exception {
        int frames = 0;
        try (CameraScale gl = new CameraScale(encoder.surface, input, output);
             BufferedOutputStream stream = new BufferedOutputStream(new DigestOutputStream(
                 new FileOutputStream(new File(directory, name)), digest))) {
            gl.listen(new Handler(Looper.getMainLooper()));
            for (int frame = 0; frame < 30; frame++) {
                Canvas canvas = gl.input().lockCanvas(null);
                try { paint(canvas, frame); }
                finally { gl.input().unlockCanvasAndPost(canvas); }
                gl.draw();
                frames += encoder.writePattern(stream, false);
            }
            frames += encoder.writePattern(stream, true);
        }
        return frames;
    }
}
