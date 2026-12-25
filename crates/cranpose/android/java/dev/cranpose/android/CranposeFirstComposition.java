package dev.cranpose.android;

import android.app.Activity;
import android.graphics.Point;
import android.graphics.Rect;
import android.os.Build;
import android.view.DisplayCutout;
import android.view.WindowManager;

import static android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT;

import java.util.ArrayDeque;
import java.util.concurrent.Executor;

/**
 * Lets the native loop compose the first frame before the window comes.
 *
 * <p>{@code NativeActivity} waits in its callbacks until the loop has taken
 * what they bring, the surface for one. While the loop composes, this class
 * holds such calls back, so that the UI thread goes on with the window. The
 * calls run in their order, each once: as soon as the composition ends, or
 * before the first call that takes something away from the loop. That call
 * waits for the loop, as it does at any other time.
 *
 * <p>{@link #begin} and {@link #end} run on the loop, all else on the UI thread.
 */
final class CranposeFirstComposition {
    /** Nobody can tell the size of the window. */
    static final long NO_SIZE = 0;
    /** A call waits for the loop, which has to take that call first. */
    static final long LOOP_AWAITED = -1;

    private final Executor uiThread;
    private final ArrayDeque<Runnable> held = new ArrayDeque<>();
    private long expectedSize = NO_SIZE;
    private boolean composes;
    private boolean loopAwaited;

    CranposeFirstComposition(Executor uiThread) {
        this.uiThread = uiThread;
    }

    /** Notes the size, in pixels, that the window will have. */
    synchronized void expectWindow(int width, int height) {
        expectedSize = ((long) width << 32) | height;
    }

    /**
     * Holds calls back from now on and returns the size of the window to
     * compose for, its width in the upper half, or holds nothing back and
     * returns {@link #NO_SIZE} or {@link #LOOP_AWAITED}.
     */
    synchronized long begin() {
        if (loopAwaited) {
            return LOOP_AWAITED;
        }
        composes = expectedSize != NO_SIZE;
        return expectedSize;
    }

    /** The composition is over: the calls held back run on the UI thread. */
    void end() {
        synchronized (this) {
            composes = false;
        }
        uiThread.execute(() -> awaitLoop(() -> {}));
    }

    /** Runs {@code call}, or holds it back and returns true while the loop composes. */
    boolean holdBack(Runnable call) {
        synchronized (this) {
            if (composes) {
                held.add(call);
                return true;
            }
            loopAwaited = true;
        }
        awaitLoop(call);
        return false;
    }

    /** Runs the calls held back and then {@code call}, composition or not. */
    void awaitLoop(Runnable call) {
        synchronized (this) {
            loopAwaited = true;
        }
        try {
            for (Runnable earlier = held.poll(); earlier != null; earlier = held.poll()) {
                earlier.run();
            }
            call.run();
        } finally {
            synchronized (this) {
                loopAwaited = false;
            }
        }
    }

    /**
     * Notes the size that the window of {@code activity} will have; the window
     * corrects a wrong one with a layout more. A free window has the bounds
     * that the window manager gave it, which Android tells since version 11.
     * Any other window fills the display.
     */
    @SuppressWarnings("deprecation")
    void expectWindowOf(Activity activity) {
        WindowManager windows = activity.getWindowManager();
        if (!activity.isInMultiWindowMode()) {
            Point size = new Point();
            windows.getDefaultDisplay().getRealSize(size);
            keepClearOfCamera(size, activity);
            expectWindow(size.x, size.y);
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Rect bounds = windows.getCurrentWindowMetrics().getBounds();
            expectWindow(bounds.width(), bounds.height());
        }
    }

    // Android keeps a window out of the camera's cutout unless the app asks for
    // it, but for a part that the status bar covers. Since Android 15 an app
    // built for it always asks.
    @SuppressWarnings("deprecation")
    private static void keepClearOfCamera(Point size, Activity activity) {
        WindowManager.LayoutParams window = activity.getWindow().getAttributes();
        boolean asks = Build.VERSION.SDK_INT < Build.VERSION_CODES.Q
                || window.layoutInDisplayCutoutMode != LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT
                || activity.getApplicationInfo().targetSdkVersion >= 35 && Build.VERSION.SDK_INT >= 35;
        DisplayCutout camera = asks ? null : activity.getWindowManager().getDefaultDisplay().getCutout();
        if (camera != null) {
            boolean statusBar = (window.flags & WindowManager.LayoutParams.FLAG_FULLSCREEN) == 0;
            size.x -= camera.getSafeInsetLeft() + camera.getSafeInsetRight();
            size.y -= camera.getSafeInsetBottom() + (statusBar ? 0 : camera.getSafeInsetTop());
        }
    }
}
