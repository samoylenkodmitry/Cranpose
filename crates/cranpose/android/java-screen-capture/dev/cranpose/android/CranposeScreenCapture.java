package dev.cranpose.android;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.PixelFormat;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.Image;
import android.media.ImageReader;
import android.media.MediaRecorder;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.SystemClock;
import android.view.Surface;

import java.io.File;
import java.io.FileOutputStream;
import java.nio.ByteBuffer;

/**
 * Consent-gated screen and view capture behind
 * {@code cranpose_services::screen_capture}, using Android's
 * {@link MediaProjection} API backed by {@link CranposeScreenCaptureService}.
 */
public final class CranposeScreenCapture {
    private static final int REQUEST_CODE = 0x5343;
    private static final int KIND_SCREENSHOT = 0;
    private static final int KIND_VIDEO = 1;
    private static final int KIND_STREAM = 2;

    private static final int STATE_IDLE = 0;
    private static final int STATE_REQUESTING_PERMISSION = 1;
    private static final int STATE_CAPTURING_SCREENSHOT = 2;
    private static final int STATE_RECORDING = 3;
    private static final int STATE_FINALIZING = 4;
    private static final int STATE_STREAMING = 5;

    private static final long SCREENSHOT_TIMEOUT_MS = 4000;

    private static final Object LOCK = new Object();
    private static int state = STATE_IDLE;
    private static int pendingKind = KIND_SCREENSHOT;
    private static int cfgWidth = 1920;
    private static int cfgHeight = 1080;
    private static int cfgFps = 60;
    private static int cfgBitrate = 12_000_000;

    private static Context appContext;
    private static int pendingResultCode;
    private static Intent pendingData;
    private static boolean awaitingService;

    private static HandlerThread workerThread;
    private static Handler workerHandler;
    private static MediaProjection projection;
    private static VirtualDisplay virtualDisplay;
    private static ImageReader imageReader;
    private static MediaRecorder recorder;
    private static File outputFile;
    private static long recordingStartedNs;
    private static long recordingStartedMs;
    private static boolean screenshotDone;
    private static byte[] streamRgbaBuf;
    private static long lastStreamFrameNs;

    private static native void nativeOnState(int nextState);
    private static native void nativeOnScreenshotReady(String path);
    private static native void nativeOnRecordingReady(
            String path, long startedAtNs, long durationMs);
    private static native void nativeOnStreamFrame(
            int width, int height, byte[] rgba, long timestampNs);
    private static native void nativeOnFailed(int kind, String reason);

    private CranposeScreenCapture() {}

    public static int cranposeScreenCaptureState() {
        synchronized (LOCK) {
            return state;
        }
    }

    public static String cranposeStartScreenCapture(
            Activity activity, int kind, int width, int height, int fps, int bitrate) {
        if (activity == null) {
            return "no active activity";
        }
        synchronized (LOCK) {
            if (state != STATE_IDLE) {
                return "busy";
            }
            appContext = activity.getApplicationContext();
            pendingKind = kind;
            cfgWidth = Math.max(256, width) & ~1;
            cfgHeight = Math.max(256, height) & ~1;
            cfgFps = Math.max(15, Math.min(120, fps));
            cfgBitrate = Math.max(1_000_000, bitrate);
            pendingData = null;
            awaitingService = false;
            setStateLocked(STATE_REQUESTING_PERMISSION);
        }
        CranposeActivity.registerActivityResultHandler(
                REQUEST_CODE, CranposeScreenCapture::handleActivityResult);
        activity.runOnUiThread(() -> {
            try {
                MediaProjectionManager manager = (MediaProjectionManager)
                        activity.getSystemService(Context.MEDIA_PROJECTION_SERVICE);
                if (manager == null) {
                    failAndReset(kind, "Screen capture service is unavailable on this device.");
                    return;
                }
                Intent intent = manager.createScreenCaptureIntent();
                activity.startActivityForResult(intent, REQUEST_CODE);
            } catch (Exception e) {
                failAndReset(kind, "Could not open screen capture prompt: " + e.getMessage());
            }
        });
        return null;
    }

    public static String cranposeStopScreenCapture(Context context) {
        Handler handler;
        boolean wasStreaming;
        synchronized (LOCK) {
            if (state == STATE_RECORDING) {
                wasStreaming = false;
                setStateLocked(STATE_FINALIZING);
                handler = ensureWorkerLocked();
            } else if (state == STATE_STREAMING) {
                wasStreaming = true;
                handler = ensureWorkerLocked();
            } else {
                return "not_recording";
            }
        }
        if (wasStreaming) {
            handler.post(CranposeScreenCapture::teardownLockedSafe);
        } else {
            handler.post(CranposeScreenCapture::finishRecordingOnWorker);
        }
        return null;
    }

    private static void handleActivityResult(Activity activity, int resultCode, Intent data) {
        int kind;
        synchronized (LOCK) {
            kind = pendingKind;
            if (state != STATE_REQUESTING_PERMISSION) {
                return;
            }
            if (resultCode != Activity.RESULT_OK || data == null) {
                setStateLocked(STATE_IDLE);
                nativeOnFailed(kind, "Screen capture permission was cancelled.");
                return;
            }
            appContext = activity.getApplicationContext();
            pendingResultCode = resultCode;
            pendingData = data;
            awaitingService = true;
        }
        try {
            Intent svc = new Intent(appContext, CranposeScreenCaptureService.class);
            if (Build.VERSION.SDK_INT >= 26) {
                appContext.startForegroundService(svc);
            } else {
                appContext.startService(svc);
            }
        } catch (Exception e) {
            failAndReset(kind, "Could not start screen capture service: " + e.getMessage());
        }
    }

    static void onForegroundServiceReady(Context serviceContext) {
        Handler handler;
        synchronized (LOCK) {
            if (!awaitingService) {
                return;
            }
            awaitingService = false;
            appContext = serviceContext.getApplicationContext();
            handler = ensureWorkerLocked();
        }
        handler.post(CranposeScreenCapture::beginCaptureOnWorker);
    }

    private static void beginCaptureOnWorker() {
        int kind;
        int resultCode;
        Intent data;
        Context ctx;
        int w;
        int h;
        int fps;
        int bitrate;
        Handler handler;
        synchronized (LOCK) {
            kind = pendingKind;
            resultCode = pendingResultCode;
            data = pendingData;
            pendingData = null;
            ctx = appContext;
            w = cfgWidth;
            h = cfgHeight;
            fps = cfgFps;
            bitrate = cfgBitrate;
            handler = workerHandler;
        }
        if (ctx == null || data == null) {
            failAndReset(kind, "Screen capture consent token was lost.");
            return;
        }
        try {
            MediaProjectionManager manager = (MediaProjectionManager)
                    ctx.getSystemService(Context.MEDIA_PROJECTION_SERVICE);
            if (manager == null) {
                failAndReset(kind, "MediaProjectionManager is unavailable.");
                return;
            }
            MediaProjection mp = manager.getMediaProjection(resultCode, data);
            if (mp == null) {
                failAndReset(kind, "The system returned no MediaProjection session.");
                return;
            }
            mp.registerCallback(new MediaProjection.Callback() {
                @Override
                public void onStop() {
                    handleProjectionStopped();
                }
            }, handler);
            synchronized (LOCK) {
                projection = mp;
            }
            int dpi = Math.max(160, ctx.getResources().getDisplayMetrics().densityDpi);
            if (kind == KIND_SCREENSHOT) {
                startScreenshotOnWorker(ctx, mp, w, h, dpi, handler);
            } else if (kind == KIND_STREAM) {
                startStreamOnWorker(mp, w, h, dpi, fps, handler);
            } else {
                startVideoOnWorker(ctx, mp, w, h, dpi, fps, bitrate, handler);
            }
        } catch (Exception e) {
            failAndReset(kind, "Screen capture failed to start: " + e.getMessage());
        }
    }

    private static void startScreenshotOnWorker(
            Context ctx, MediaProjection mp, int w, int h, int dpi, Handler handler) {
        synchronized (LOCK) {
            screenshotDone = false;
            setStateLocked(STATE_CAPTURING_SCREENSHOT);
        }
        ImageReader reader = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 2);
        synchronized (LOCK) {
            imageReader = reader;
        }
        reader.setOnImageAvailableListener(r -> {
            synchronized (LOCK) {
                if (screenshotDone) {
                    return;
                }
            }
            Image image = null;
            try {
                image = r.acquireLatestImage();
                if (image == null) {
                    return;
                }
                synchronized (LOCK) {
                    if (screenshotDone) {
                        return;
                    }
                    screenshotDone = true;
                }
                String path = writeImagePng(ctx, image);
                teardownLockedSafe();
                nativeOnScreenshotReady(path);
            } catch (Exception e) {
                synchronized (LOCK) {
                    screenshotDone = true;
                }
                failAndReset(KIND_SCREENSHOT, "Could not save screenshot: " + e.getMessage());
            } finally {
                if (image != null) {
                    image.close();
                }
            }
        }, handler);
        VirtualDisplay vd = mp.createVirtualDisplay(
                "CranposeScreenshot", w, h, dpi,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                reader.getSurface(), null, handler);
        synchronized (LOCK) {
            virtualDisplay = vd;
        }
        handler.postDelayed(() -> {
            synchronized (LOCK) {
                if (screenshotDone || state != STATE_CAPTURING_SCREENSHOT) {
                    return;
                }
                screenshotDone = true;
            }
            failAndReset(
                    KIND_SCREENSHOT,
                    "No screen capture frame arrived within 4 s.");
        }, SCREENSHOT_TIMEOUT_MS);
    }

    private static String writeImagePng(Context ctx, Image image) throws Exception {
        int width = image.getWidth();
        int height = image.getHeight();
        Image.Plane plane = image.getPlanes()[0];
        ByteBuffer buffer = plane.getBuffer();
        int pixelStride = plane.getPixelStride();
        int rowStride = plane.getRowStride();
        int rowPadding = rowStride - pixelStride * width;
        Bitmap padded = Bitmap.createBitmap(
                width + rowPadding / pixelStride, height, Bitmap.Config.ARGB_8888);
        padded.copyPixelsFromBuffer(buffer);
        Bitmap cropped = rowPadding == 0
                ? padded
                : Bitmap.createBitmap(padded, 0, 0, width, height);
        File dir = new File(ctx.getCacheDir(), "cranpose-captures");
        if (!dir.exists() && !dir.mkdirs()) {
            throw new IllegalStateException("could not create capture cache directory");
        }
        File out = new File(dir, "shot-" + System.currentTimeMillis() + ".png");
        try (FileOutputStream fos = new FileOutputStream(out)) {
            if (!cropped.compress(Bitmap.CompressFormat.PNG, 100, fos)) {
                throw new IllegalStateException("PNG compression failed");
            }
        } finally {
            if (cropped != padded) {
                cropped.recycle();
            }
            padded.recycle();
        }
        return out.getAbsolutePath();
    }

    private static void startStreamOnWorker(
            MediaProjection mp, int w, int h, int dpi, int fps, Handler handler) {
        final long minIntervalNs = 1_000_000_000L / Math.max(1, Math.min(30, fps));
        synchronized (LOCK) {
            lastStreamFrameNs = 0L;
            setStateLocked(STATE_STREAMING);
        }
        ImageReader reader = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 2);
        synchronized (LOCK) {
            imageReader = reader;
        }
        reader.setOnImageAvailableListener(r -> {
            Image image = null;
            try {
                image = r.acquireLatestImage();
                if (image == null) {
                    return;
                }
                synchronized (LOCK) {
                    if (state != STATE_STREAMING) {
                        return;
                    }
                }
                long nowNs = SystemClock.elapsedRealtimeNanos();
                if (lastStreamFrameNs != 0L && nowNs - lastStreamFrameNs < minIntervalNs) {
                    return;
                }
                lastStreamFrameNs = nowNs;
                int width = image.getWidth();
                int height = image.getHeight();
                Image.Plane plane = image.getPlanes()[0];
                ByteBuffer buf = plane.getBuffer();
                int pixelStride = plane.getPixelStride();
                int rowStride = plane.getRowStride();
                int packedRow = width * 4;
                int needed = packedRow * height;
                if (streamRgbaBuf == null || streamRgbaBuf.length != needed) {
                    streamRgbaBuf = new byte[needed];
                }
                if (pixelStride == 4 && rowStride == packedRow) {
                    buf.rewind();
                    buf.get(streamRgbaBuf, 0, needed);
                } else {
                    for (int y = 0; y < height; y++) {
                        buf.position(y * rowStride);
                        if (pixelStride == 4) {
                            buf.get(streamRgbaBuf, y * packedRow, packedRow);
                        } else {
                            for (int x = 0; x < width; x++) {
                                int off = y * rowStride + x * pixelStride;
                                int dst = y * packedRow + x * 4;
                                streamRgbaBuf[dst] = buf.get(off);
                                streamRgbaBuf[dst + 1] = buf.get(off + 1);
                                streamRgbaBuf[dst + 2] = buf.get(off + 2);
                                streamRgbaBuf[dst + 3] = (byte) 0xFF;
                            }
                        }
                    }
                }
                nativeOnStreamFrame(width, height, streamRgbaBuf, nowNs);
            } catch (Exception ignored) {
            } finally {
                if (image != null) {
                    image.close();
                }
            }
        }, handler);
        VirtualDisplay vd = mp.createVirtualDisplay(
                "CranposeStream", w, h, dpi,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                reader.getSurface(), null, handler);
        synchronized (LOCK) {
            virtualDisplay = vd;
        }
    }

    private static void startVideoOnWorker(
            Context ctx, MediaProjection mp, int w, int h, int dpi,
            int fps, int bitrate, Handler handler) throws Exception {
        File dir = new File(ctx.getCacheDir(), "cranpose-captures");
        if (!dir.exists() && !dir.mkdirs()) {
            throw new IllegalStateException("could not create capture cache directory");
        }
        File out = new File(dir, "rec-" + System.currentTimeMillis() + ".mp4");
        MediaRecorder mr = prepareRecorder(ctx, out, w, h, fps, bitrate);
        Surface surface = mr.getSurface();
        VirtualDisplay vd = mp.createVirtualDisplay(
                "CranposeRecording", w, h, dpi,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                surface, null, handler);
        synchronized (LOCK) {
            outputFile = out;
            recorder = mr;
            virtualDisplay = vd;
            recordingStartedNs = SystemClock.elapsedRealtimeNanos();
            recordingStartedMs = SystemClock.elapsedRealtime();
        }
        mr.start();
        synchronized (LOCK) {
            setStateLocked(STATE_RECORDING);
        }
    }

    @SuppressWarnings("deprecation")
    private static MediaRecorder prepareRecorder(
            Context ctx, File out, int w, int h, int fps, int bitrate) throws Exception {
        int[] encoders = Build.VERSION.SDK_INT >= 24
                ? new int[]{MediaRecorder.VideoEncoder.HEVC, MediaRecorder.VideoEncoder.H264}
                : new int[]{MediaRecorder.VideoEncoder.H264};
        Exception last = null;
        for (int enc : encoders) {
            MediaRecorder mr = Build.VERSION.SDK_INT >= 31
                    ? new MediaRecorder(ctx)
                    : new MediaRecorder();
            try {
                mr.setVideoSource(MediaRecorder.VideoSource.SURFACE);
                mr.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4);
                mr.setVideoEncoder(enc);
                mr.setVideoSize(w, h);
                mr.setVideoFrameRate(fps);
                mr.setVideoEncodingBitRate(bitrate);
                mr.setOutputFile(out.getAbsolutePath());
                mr.prepare();
                return mr;
            } catch (Exception e) {
                last = e;
                try {
                    mr.release();
                } catch (Exception ignored) {
                }
            }
        }
        throw last != null ? last : new IllegalStateException("no supported video encoder");
    }

    private static void finishRecordingOnWorker() {
        MediaRecorder mr;
        File out;
        long startedNs;
        long durationMs;
        synchronized (LOCK) {
            mr = recorder;
            recorder = null;
            out = outputFile;
            outputFile = null;
            startedNs = recordingStartedNs;
            durationMs = Math.max(0L, SystemClock.elapsedRealtime() - recordingStartedMs);
        }
        String stopError = null;
        if (mr != null) {
            try {
                mr.stop();
            } catch (Exception e) {
                stopError = e.getMessage();
            } finally {
                try {
                    mr.release();
                } catch (Exception ignored) {
                }
            }
        }
        teardownLockedSafe();
        if (stopError != null || out == null || !out.isFile() || out.length() < 1024) {
            if (out != null && out.exists()) {
                out.delete();
            }
            String reason = stopError != null
                    ? "Screen recording captured no video frames: " + stopError
                    : "Screen recording produced no video frames.";
            nativeOnFailed(KIND_VIDEO, reason);
            return;
        }
        nativeOnRecordingReady(out.getAbsolutePath(), startedNs, durationMs);
    }

    private static void handleProjectionStopped() {
        int current;
        Handler handler;
        synchronized (LOCK) {
            current = state;
            handler = workerHandler;
        }
        if (current == STATE_RECORDING && handler != null) {
            synchronized (LOCK) {
                setStateLocked(STATE_FINALIZING);
            }
            handler.post(CranposeScreenCapture::finishRecordingOnWorker);
        } else if (current == STATE_STREAMING) {
            teardownLockedSafe();
        } else if (current == STATE_CAPTURING_SCREENSHOT) {
            failAndReset(KIND_SCREENSHOT, "Screen capture session ended before a frame arrived.");
        }
    }

    private static void failAndReset(int kind, String reason) {
        teardownLockedSafe();
        nativeOnFailed(kind, reason);
    }

    private static void teardownLockedSafe() {
        VirtualDisplay vd;
        ImageReader ir;
        MediaRecorder mr;
        MediaProjection mp;
        Context ctx;
        synchronized (LOCK) {
            vd = virtualDisplay;
            virtualDisplay = null;
            ir = imageReader;
            imageReader = null;
            mr = recorder;
            recorder = null;
            mp = projection;
            projection = null;
            ctx = appContext;
            awaitingService = false;
            pendingData = null;
            setStateLocked(STATE_IDLE);
        }
        if (vd != null) {
            try { vd.release(); } catch (Exception ignored) {}
        }
        if (ir != null) {
            try { ir.close(); } catch (Exception ignored) {}
        }
        if (mr != null) {
            try { mr.release(); } catch (Exception ignored) {}
        }
        if (mp != null) {
            try { mp.stop(); } catch (Exception ignored) {}
        }
        if (ctx != null) {
            try {
                ctx.stopService(new Intent(ctx, CranposeScreenCaptureService.class));
            } catch (Exception ignored) {}
        }
    }

    private static Handler ensureWorkerLocked() {
        if (workerThread == null) {
            workerThread = new HandlerThread("CranposeScreenCapture");
            workerThread.start();
            workerHandler = new Handler(workerThread.getLooper());
        }
        return workerHandler;
    }

    private static void setStateLocked(int next) {
        if (state != next) {
            state = next;
            nativeOnState(next);
        }
    }
}
