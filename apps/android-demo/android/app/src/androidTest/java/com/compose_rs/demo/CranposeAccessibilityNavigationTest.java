package com.compose_rs.demo;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Instrumentation;
import android.app.UiAutomation;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Rect;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;

import androidx.lifecycle.Lifecycle;
import androidx.test.core.app.ActivityScenario;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;

import dev.cranpose.android.CranposeActivity;

import org.junit.Test;
import org.junit.runner.RunWith;

import java.util.ArrayList;
import java.util.List;
import java.util.function.IntPredicate;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

@RunWith(AndroidJUnit4.class)
public final class CranposeAccessibilityNavigationTest {
    private final Instrumentation instrumentation = InstrumentationRegistry.getInstrumentation();

    @Test
    public void reconnectPublishesThePageRenderedWhileAccessibilityWasDisabled() throws Exception {
        UiAutomation automation = instrumentation.getUiAutomation();
        Context context = instrumentation.getTargetContext();
        try (ActivityScenario<CranposeActivity> scenario = launchScreen()) {
            Rect target = awaitPage(automation, "Library page", "Settings page");
            automation = instrumentation.getUiAutomation(UiAutomation.FLAG_DONT_USE_ACCESSIBILITY);
            awaitAccessibilityDisabled(context);
            tap(target.centerX(), target.centerY());
            awaitBackground(automation, CranposeAccessibilityNavigationTest::green,
                    "Settings must render green before its hierarchy is checked");
            automation = instrumentation.getUiAutomation();
            awaitPage(automation, "Settings page", "Library page");
        }
    }

    @Test
    public void connectedAccessibilityTracksPageChangesInBothDirections() {
        UiAutomation automation = instrumentation.getUiAutomation();
        try (ActivityScenario<CranposeActivity> scenario = launchScreen()) {
            for (String expected : new String[] {"Settings page", "Library page"}) {
                String previous = expected.equals("Settings page") ? "Library page" : "Settings page";
                Rect target = awaitPage(automation, previous, expected);
                tap(target.centerX(), target.centerY());
                awaitPage(automation, expected, previous);
            }
        }
    }

    @Test
    public void stoppedAndResumedActivityKeepsItsPageAndDraws() {
        UiAutomation automation = instrumentation.getUiAutomation();
        try (ActivityScenario<CranposeActivity> scenario = launchScreen()) {
            Rect target = awaitPage(automation, "Library page", "Settings page");
            tap(target.centerX(), target.centerY());
            awaitPage(automation, "Settings page", "Library page");
            // Stopped, the activity loses its window's surface, as when the
            // user leaves the app; resumed, it gets a new one.
            scenario.moveToState(Lifecycle.State.CREATED);
            scenario.moveToState(Lifecycle.State.RESUMED);
            target = awaitPage(automation, "Settings page", "Library page");
            awaitBackground(automation, CranposeAccessibilityNavigationTest::green,
                    "The resumed activity must draw the page it showed before it stopped");
            tap(target.centerX(), target.centerY());
            awaitPage(automation, "Library page", "Settings page");
            awaitBackground(automation, CranposeAccessibilityNavigationTest::blue,
                    "The resumed activity must draw the page its input opened");
        }
    }

    @Test
    public void theRootOfThePageCoversTheWindow() {
        UiAutomation automation = instrumentation.getUiAutomation();
        try (ActivityScenario<CranposeActivity> scenario = launchScreen()) {
            awaitPage(automation, "Library page", "Settings page");
            Rect window = new Rect();
            scenario.onActivity(activity -> {
                View view = activity.getWindow().getDecorView();
                window.set(0, 0, view.getWidth(), view.getHeight());
            });
            // The animation that opens a window scales the bounds that a service reads.
            long deadline = SystemClock.uptimeMillis() + 5000;
            AccessibilityNodeInfo root;
            Rect bounds = new Rect();
            do {
                SystemClock.sleep(100);
                root = automation.getRootInActiveWindow();
                root.getBoundsInScreen(bounds);
            } while (bounds.width() != window.width() && SystemClock.uptimeMillis() < deadline);
            assertTrue("The root must be enabled", root.isEnabled());
            assertTrue("The root must be visible", root.isVisibleToUser());
            assertEquals("The root must be as wide as the window", window.width(), bounds.width());
            assertEquals("The root must be as high as the window", window.height(), bounds.height());
        }
    }

    /** The app builds its tree for the first read, so one read has to find the page. */
    @Test
    public void oneReadFindsThePageThatNoServiceReadBefore() {
        assertTheFirstReadFindsThePage(Lifecycle.State.RESUMED);
    }

    /** Behind a dialog or beside another app the activity is paused and draws nothing. */
    @Test
    public void oneReadFindsThePageOfAPausedActivity() {
        assertTheFirstReadFindsThePage(Lifecycle.State.STARTED);
    }

    private void assertTheFirstReadFindsThePage(Lifecycle.State state) {
        Context context = instrumentation.getTargetContext();
        UiAutomation automation =
                instrumentation.getUiAutomation(UiAutomation.FLAG_DONT_USE_ACCESSIBILITY);
        awaitAccessibilityDisabled(context);
        try (ActivityScenario<CranposeActivity> scenario = launchScreen()) {
            awaitBackground(automation, CranposeAccessibilityNavigationTest::blue,
                    "The page must be on the screen before it is read");
            scenario.moveToState(state);
            automation = instrumentation.getUiAutomation();
            AccessibilityServiceInfo service = automation.getServiceInfo();
            service.flags |= AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS;
            automation.setServiceInfo(service);
            List<String> labels = new ArrayList<>();
            for (AccessibilityWindowInfo window : awaitAppWindows(automation)) {
                visit(window.getRoot(), "Library page", labels);
            }
            assertTrue("The first read must find the page; hierarchy=" + labels,
                    labels.contains("Library page"));
        }
    }

    /** The windows of apps on the screen. Their content stays unread. */
    private static List<AccessibilityWindowInfo> awaitAppWindows(UiAutomation automation) {
        long deadline = SystemClock.uptimeMillis() + 3000;
        List<AccessibilityWindowInfo> windows = new ArrayList<>();
        do {
            SystemClock.sleep(100);
            for (AccessibilityWindowInfo window : automation.getWindows()) {
                if (window.getType() == AccessibilityWindowInfo.TYPE_APPLICATION) windows.add(window);
            }
        } while (windows.isEmpty() && SystemClock.uptimeMillis() < deadline);
        return windows;
    }

    private ActivityScenario<CranposeActivity> launchScreen() {
        Intent intent = new Intent(instrumentation.getTargetContext(), CranposeActivity.class)
                .putExtra("test_screen", "accessibility_navigation");
        ActivityScenario<CranposeActivity> scenario = ActivityScenario.launch(intent);
        scenario.onActivity(activity -> activity.cranposeSetKeepScreenOn(true));
        return scenario;
    }

    private static boolean green(int pixel) {
        return Color.green(pixel) > 240 && Color.blue(pixel) < 15;
    }

    private static boolean blue(int pixel) {
        return Color.blue(pixel) > 240 && Color.green(pixel) < 15;
    }

    /** Waits up to three seconds for a frame whose page background passes {@code expected}. */
    private static void awaitBackground(UiAutomation automation, IntPredicate expected, String message) {
        long deadline = SystemClock.uptimeMillis() + 3000;
        int lastPixel = 0;
        do {
            Bitmap frame = automation.takeScreenshot();
            assertNotNull("The rendered page must be captured", frame);
            try {
                lastPixel = frame.getPixel(frame.getWidth() / 2, frame.getHeight() / 4);
                if (expected.test(lastPixel)) return;
            } finally {
                frame.recycle();
            }
            SystemClock.sleep(100);
        } while (SystemClock.uptimeMillis() < deadline);
        throw new AssertionError(message + " (lastPixel=" + String.format("#%08x", lastPixel) + ")");
    }

    private static void awaitAccessibilityDisabled(Context context) {
        AccessibilityManager manager = context.getSystemService(AccessibilityManager.class);
        long deadline = SystemClock.uptimeMillis() + 3000;
        while (manager.isEnabled() && SystemClock.uptimeMillis() < deadline) {
            SystemClock.sleep(25);
        }
        assertFalse("The test must navigate with accessibility disconnected", manager.isEnabled());
    }

    private Rect awaitPage(UiAutomation automation, String expected, String absent) {
        long deadline = SystemClock.uptimeMillis() + 3000;
        List<String> labels = new ArrayList<>();
        do {
            labels.clear();
            AccessibilityNodeInfo root = automation.getRootInActiveWindow();
            Rect bounds = visit(root, expected, labels);
            if (bounds != null && !labels.contains(absent)) return bounds;
            SystemClock.sleep(50);
        } while (SystemClock.uptimeMillis() < deadline);
        throw new AssertionError("Expected " + expected + " without " + absent + "; hierarchy=" + labels);
    }

    private static Rect visit(AccessibilityNodeInfo node, String expected, List<String> labels) {
        if (node == null) return null;
        Rect found = null;
        CharSequence description = node.getContentDescription();
        String label = description == null ? "" : description.toString();
        labels.add(label);
        if (label.equals(expected)) {
            Rect bounds = new Rect();
            node.getBoundsInScreen(bounds);
            if (!bounds.isEmpty()) found = bounds;
        }
        for (int index = 0; index < node.getChildCount(); index++) {
            Rect child = visit(node.getChild(index), expected, labels);
            if (child != null) found = child;
        }
        return found;
    }

    private void tap(float x, float y) {
        long down = SystemClock.uptimeMillis();
        for (int action : new int[] {MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP}) {
            MotionEvent event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, y, 0);
            try {
                instrumentation.sendPointerSync(event);
            } finally {
                event.recycle();
            }
        }
    }
}
