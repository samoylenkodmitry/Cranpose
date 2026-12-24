package com.compose_rs.demo;

import android.app.Instrumentation;
import android.app.UiAutomation;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.graphics.Bitmap;
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;

import androidx.test.core.app.ActivityScenario;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;

import dev.cranpose.android.CranposeActivity;
import org.junit.Test;
import org.junit.runner.RunWith;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.Locale;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

/**
 * The app loses its GPU device within a frame, while the old surface still
 * holds the window, and draws on with a new device.
 */
@RunWith(AndroidJUnit4.class)
public final class CranposeGpuDeviceLossTest {
    private static final String NEW_DEVICE = "[gpu-device] opened a new device";
    private static final long LOSS_TIMEOUT_MS = 20_000;
    private static final long PICTURE_TIMEOUT_MS = 10_000;
    // A page that turns black, or shows one picture of the new device and
    // stops, changes once or twice.
    private static final int PICTURE_CHANGES = 5;

    private final Instrumentation instrumentation = InstrumentationRegistry.getInstrumentation();

    @Test
    public void anAnimatedPageMovesOnAfterItsDeviceWasLost() throws IOException {
        assertTrue("the drill runs in a debuggable app alone",
                (instrumentation.getTargetContext().getApplicationInfo().flags
                        & ApplicationInfo.FLAG_DEBUGGABLE) != 0);
        UiAutomation automation = instrumentation.getUiAutomation();
        String sinceLaunch = logSinceNow();
        Intent intent = new Intent(instrumentation.getTargetContext(), CranposeActivity.class)
                .putExtra("tab", "animations")
                .putExtra("cranpose_lose_gpu_device", true);
        try (ActivityScenario<CranposeActivity> scenario = ActivityScenario.launch(intent)) {
            scenario.onActivity(activity -> activity.cranposeSetKeepScreenOn(true));
            assertTrue("the drill lost no device within a frame", awaitLog(automation, sinceLaunch,
                    "[gpu-device] the drill lost the device within a frame"));
            assertTrue("the app opened no new device",
                    awaitLog(automation, sinceLaunch, NEW_DEVICE));
            assertTrue("the page stands still after its device was lost",
                    awaitMotion(automation));
            String log = shell(automation, sinceLaunch);
            assertEquals("the new device was lost too",
                    log.indexOf(NEW_DEVICE), log.lastIndexOf(NEW_DEVICE));
        }
    }

    // The command that prints what the device logs from now on.
    private static String logSinceNow() {
        long now = System.currentTimeMillis();
        return String.format(Locale.ROOT, "logcat -d -T %d.%03d", now / 1000, now % 1000);
    }

    private static boolean awaitLog(UiAutomation automation, String log, String line)
            throws IOException {
        long deadline = SystemClock.uptimeMillis() + LOSS_TIMEOUT_MS;
        while (SystemClock.uptimeMillis() < deadline) {
            if (shell(automation, log).contains(line)) {
                return true;
            }
            SystemClock.sleep(200);
        }
        return false;
    }

    private static boolean awaitMotion(UiAutomation automation) {
        long deadline = SystemClock.uptimeMillis() + PICTURE_TIMEOUT_MS;
        int[] shown = middle(automation);
        int changes = 0;
        while (changes < PICTURE_CHANGES && SystemClock.uptimeMillis() < deadline) {
            SystemClock.sleep(200);
            int[] next = middle(automation);
            if (shown != null && next != null && !Arrays.equals(shown, next)) {
                changes++;
            }
            shown = next;
        }
        return changes == PICTURE_CHANGES;
    }

    // The middle of the screen, so the clock in the status bar moves nothing.
    private static int[] middle(UiAutomation automation) {
        Bitmap screen = automation.takeScreenshot();
        if (screen == null) {
            return null;
        }
        int width = screen.getWidth() * 6 / 10;
        int height = screen.getHeight() * 6 / 10;
        int[] pixels = new int[width * height];
        screen.getPixels(pixels, 0, width, screen.getWidth() / 5, screen.getHeight() / 5,
                width, height);
        screen.recycle();
        return pixels;
    }

    private static String shell(UiAutomation automation, String command) throws IOException {
        ParcelFileDescriptor output = automation.executeShellCommand(command);
        try (InputStream input = new ParcelFileDescriptor.AutoCloseInputStream(output)) {
            ByteArrayOutputStream text = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            for (int read; (read = input.read(buffer)) != -1; ) {
                text.write(buffer, 0, read);
            }
            return text.toString(StandardCharsets.UTF_8.name());
        }
    }
}
