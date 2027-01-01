package dev.cranpose.android;

import android.annotation.TargetApi;
import android.app.Activity;
import android.app.NativeActivity;
import android.graphics.Rect;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.util.SparseArray;
import android.util.SparseIntArray;
import android.view.DragAndDropPermissions;
import android.view.DragEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.WindowManager;
import android.window.BackEvent;
import android.window.OnBackAnimationCallback;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.content.UriPermission;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.text.BreakIterator;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;

/**
 * A {@link NativeActivity} that exposes the Storage Access Framework to
 * Cranpose's native file picker.
 *
 * <p>Apps that want {@code cranpose_services::file_picker} on Android declare
 * this class (or a subclass) as their launcher activity. The Rust backend calls
 * {@link #cranposePickFile(long)} / {@link #cranposePickFolder(long)} /
 * {@link #cranposePickFolderStreaming(long)} over JNI; the chosen
 * {@code content://} document URIs are reported back <em>without copying any
 * data</em>. A picked file is later opened on demand through
 * {@link #cranposeOpenUri(String)}, which hands the provider's descriptor to
 * Rust, so even a multi-gigabyte folder is selected instantly and each file is
 * streamed only when it is actually read.
 *
 * <p>The folder picker uses {@code ACTION_OPEN_DOCUMENT_TREE}, so the user can
 * choose a folder served by any document provider the device exposes — local
 * storage, cloud, or a mounted WebDAV share — rather than a private path.
 *
 * <p>{@link #cranposePickFolderStreaming(long)} resolves the selection at once
 * and then walks the tree on a worker thread, reporting files in batches as it
 * finds them ({@link #nativeOnFolderEntries}). A slow provider (a mounted WebDAV
 * share with thousands of files) therefore no longer freezes the app: the first
 * tracks appear and can be played while the rest keep streaming in.
 */
public class CranposeActivity extends NativeActivity {
    private final CranposePointerIcons cranposePointerIcons = new CranposePointerIcons();

    /** Applies the shared UI cursor to mouse and stylus hover targets. */
    public void cranposeSetPointerIcon(int type, long identity, byte[] rgba, int width,
            int height, float hotspotX, float hotspotY) {
        cranposePointerIcons.apply(this, type, identity, rgba, width, height, hotspotX, hotspotY);
    }

    private static native boolean nativeOnBackInvoked();

    private static final int BACK_GESTURE_STARTED = 0;
    private static final int BACK_GESTURE_PROGRESSED = 1;
    private static final int BACK_GESTURE_CANCELLED = 2;

    /** A step of a predictive back gesture; {@code edge} is a {@link BackEvent} edge. */
    private static native void nativeOnBackGesture(int kind, float progress, int edge);
    private static native void nativeOnIncomingText(String text);
    private static native void nativeOnIncomingContent(String name, String mimeType, String uri);
    private static native void nativeOnDragHover(int kind, float xPx, float yPx, int kindMask);
    private static native void nativeOnDrop(
            float xPx, float yPx, String text, String html, String encodedUris);
    private static native void nativeOnOutgoingDragEnded(boolean accepted);
    private DragAndDropPermissions cranposeDropPermissions;
    private boolean cranposeOutgoingDragActive;
    private boolean cranposeDragHovers;
    private static native void nativeOnTrimMemory(int level);
    private static native void nativeOnPermissionsResult(String results);
    private static native void nativeOnScreenshotCaptured();
    private static native void nativeOnPlayerDisplayModeChanged(int mode);
    private Object cranposeScreenCaptureCallback;

    /** Callback registered by an optional declared service that needs the result Intent. */
    public interface ServiceActivityResultHandler {
        void onActivityResult(Activity activity, int resultCode, Intent data);
    }

    private static final java.util.concurrent.ConcurrentHashMap<Integer, ServiceActivityResultHandler>
            SERVICE_ACTIVITY_RESULTS = new java.util.concurrent.ConcurrentHashMap<>();

    /** Registers a handler for an optional service's activity request code. */
    public static void registerActivityResultHandler(
            int requestCode, ServiceActivityResultHandler handler) {
        if (handler == null) {
            SERVICE_ACTIVITY_RESULTS.remove(requestCode);
        } else {
            SERVICE_ACTIVITY_RESULTS.put(requestCode, handler);
        }
    }

    private static native void nativeOnMediaAudioFocus(int focus);
    private static native void nativeOnMediaCommand(int command, long positionMs);

    /** What the rest of the device is doing with the output. */
    static void onMediaAudioFocus(int focus) {
        nativeOnMediaAudioFocus(focus);
    }

    /** A button pressed on the lock screen, the notification or a headset. */
    static void onMediaCommand(int command, long positionMs) {
        nativeOnMediaCommand(command, positionMs);
    }
    public void cranposeSetKeepScreenOn(boolean enabled) {
        runOnUiThread(() -> {
            if (enabled) {
                getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        });
    }
    public void cranposeSetScreenCaptureProtected(boolean enabled) {
        runOnUiThread(() -> {
            if (enabled) {
                getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
            } else {
                getWindow().clearFlags(WindowManager.LayoutParams.FLAG_SECURE);
            }
        });
    }
    public void cranposeMoveToBackground() { moveTaskToBack(true); }

    private static final int DISPLAY_MODE_NORMAL = 0;
    private static final int DISPLAY_MODE_FULLSCREEN = 1;
    private static final int DISPLAY_MODE_PICTURE_IN_PICTURE = 2;
    private static final String ANDROID_XML_NS = "http://schemas.android.com/apk/res/android";
    private Boolean cachedManifestSupportsPip;

    /** Reports whether this device and manifest allow Picture-in-Picture mode. */
    public boolean cranposeSupportsPictureInPicture() {
        if (Build.VERSION.SDK_INT < 26) {
            return false;
        }
        if (!getPackageManager().hasSystemFeature(
                android.content.pm.PackageManager.FEATURE_PICTURE_IN_PICTURE)) {
            return false;
        }
        if (cachedManifestSupportsPip == null) {
            cachedManifestSupportsPip = manifestDeclaresPictureInPicture();
        }
        return cachedManifestSupportsPip;
    }

    private boolean manifestDeclaresPictureInPicture() {
        String fullClass = getComponentName().getClassName();
        String localClass = getLocalClassName();
        String simpleSuffix = "." + getClass().getSimpleName();
        try (android.content.res.XmlResourceParser parser =
                getAssets().openXmlResourceParser("AndroidManifest.xml")) {
            int event = parser.getEventType();
            while (event != org.xmlpull.v1.XmlPullParser.END_DOCUMENT) {
                if (event == org.xmlpull.v1.XmlPullParser.START_TAG
                        && "activity".equals(parser.getName())) {
                    String name = parser.getAttributeValue(ANDROID_XML_NS, "name");
                    if (name != null
                            && (name.equals(fullClass)
                                    || name.equals(localClass)
                                    || name.endsWith(simpleSuffix))) {
                        return parser.getAttributeBooleanValue(
                                ANDROID_XML_NS, "supportsPictureInPicture", false);
                    }
                }
                event = parser.next();
            }
        } catch (Exception ignored) {
            return false;
        }
        return false;
    }

    /** Transitions system chrome or enters Picture-in-Picture for player display modes. */
    public boolean cranposeRequestPlayerDisplayMode(int mode) {
        if (mode == DISPLAY_MODE_PICTURE_IN_PICTURE) {
            if (Build.VERSION.SDK_INT < 26 || !cranposeSupportsPictureInPicture()) {
                return false;
            }
            runOnUiThread(() -> {
                try {
                    android.app.PictureInPictureParams params =
                            new android.app.PictureInPictureParams.Builder()
                                    .setAspectRatio(new android.util.Rational(16, 9))
                                    .build();
                    enterPictureInPictureMode(params);
                } catch (Exception error) {
                    android.util.Log.w("cranpose", "enterPictureInPictureMode failed", error);
                    nativeOnPlayerDisplayModeChanged(DISPLAY_MODE_NORMAL);
                }
            });
            return true;
        }
        if (mode == DISPLAY_MODE_FULLSCREEN || mode == DISPLAY_MODE_NORMAL) {
            final boolean immersive = mode == DISPLAY_MODE_FULLSCREEN;
            runOnUiThread(() -> applyPlayerFullscreen(immersive));
            return true;
        }
        return false;
    }

    @SuppressWarnings("deprecation")
    private void applyPlayerFullscreen(boolean immersive) {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController controller = getWindow().getInsetsController();
            if (controller == null) {
                return;
            }
            if (immersive) {
                controller.setSystemBarsBehavior(
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                controller.hide(WindowInsets.Type.systemBars());
            } else {
                controller.show(WindowInsets.Type.systemBars());
            }
        } else {
            View decor = getWindow().getDecorView();
            int flags = decor.getSystemUiVisibility();
            int mask = View.SYSTEM_UI_FLAG_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                    | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY;
            decor.setSystemUiVisibility(immersive ? (flags | mask) : (flags & ~mask));
        }
    }

    @Override
    public void onPictureInPictureModeChanged(
            boolean isInPictureInPictureMode, android.content.res.Configuration newConfig) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig);
        try {
            nativeOnPlayerDisplayModeChanged(
                    isInPictureInPictureMode
                            ? DISPLAY_MODE_PICTURE_IN_PICTURE
                            : DISPLAY_MODE_NORMAL);
        } catch (UnsatisfiedLinkError ignored) {
        }
    }

    // The bar appearance flags the theme gave this window, restored for
    // SystemBarIcons::FollowSystem; read before the first change.
    private int themeBarAppearance = -1;

    /** 0 follows the system theme, 1 shows dark icons and 2 light icons. */
    public void cranposeSetSystemBarIcons(int icons) {
        runOnUiThread(() -> applySystemBarIcons(icons));
    }

    @SuppressWarnings("deprecation")
    private void applySystemBarIcons(int icons) {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController controller = getWindow().getInsetsController();
            if (controller == null) return;
            int mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                    | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
            if (themeBarAppearance < 0) themeBarAppearance = controller.getSystemBarsAppearance() & mask;
            controller.setSystemBarsAppearance(icons == 1 ? mask : icons == 2 ? 0 : themeBarAppearance, mask);
        } else {
            View decor = getWindow().getDecorView();
            int mask = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR
                    | (Build.VERSION.SDK_INT >= 26 ? View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR : 0);
            int flags = decor.getSystemUiVisibility();
            if (themeBarAppearance < 0) themeBarAppearance = flags & mask;
            int light = icons == 1 ? mask : icons == 2 ? 0 : themeBarAppearance;
            decor.setSystemUiVisibility((flags & ~mask) | light);
        }
    }

    public int cranposeThermalStatus() {
        if (Build.VERSION.SDK_INT < 29) {
            return 0;
        }
        android.os.PowerManager manager = getSystemService(android.os.PowerManager.class);
        return manager == null ? 0 : manager.getCurrentThermalStatus();
    }

    public int cranposeBatteryStatus() {
        try {
            Intent battery = registerReceiver(
                    null, new android.content.IntentFilter(Intent.ACTION_BATTERY_CHANGED));
            if (battery == null) {
                return 0x100 | 100;
            }
            int level = battery.getIntExtra(android.os.BatteryManager.EXTRA_LEVEL, -1);
            int scale = battery.getIntExtra(android.os.BatteryManager.EXTRA_SCALE, -1);
            int percent = level >= 0 && scale > 0 ? level * 100 / scale : 100;
            int status = battery.getIntExtra(android.os.BatteryManager.EXTRA_STATUS, -1);
            boolean charging = status == android.os.BatteryManager.BATTERY_STATUS_CHARGING
                    || status == android.os.BatteryManager.BATTERY_STATUS_FULL;
            return (percent & 0xff) | (charging ? 0x100 : 0);
        } catch (Exception error) {
            return 0x100 | 100;
        }
    }

    public boolean cranposeUnrestrictedBackgroundWork() {
        android.os.PowerManager manager = getSystemService(android.os.PowerManager.class);
        return manager == null || manager.isIgnoringBatteryOptimizations(getPackageName());
    }

    public void cranposeRequestUnrestrictedBackgroundWork() {
        runOnUiThread(() -> {
            Intent settings = new Intent(
                    android.provider.Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS);
            try {
                startActivity(settings);
            } catch (android.content.ActivityNotFoundException first) {
                try {
                    startActivity(new Intent(android.provider.Settings.ACTION_SETTINGS));
                } catch (android.content.ActivityNotFoundException ignored) {
                }
            }
        });
    }

    public byte[] cranposeReadBundledAsset(String path) {
        try (InputStream input = getAssets().open(path);
             ByteArrayOutputStream output = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[65536];
            int read;
            while ((read = input.read(buffer)) != -1) {
                output.write(buffer, 0, read);
            }
            return output.toByteArray();
        } catch (IOException error) {
            return null;
        }
    }

    /** Manifest meta-data key {@link NativeActivity} uses to name the native library. */
    private static final String NATIVE_LIB_NAME_META_DATA = "android.app.lib_name";

    /** Library name {@link NativeActivity} falls back to when the meta-data is absent. */
    private static final String DEFAULT_NATIVE_LIB_NAME = "main";

    private static final int REQUEST_BASE = 0x0C9A0000;
    /** Permissions the person refused once, by name: see onRequestPermissionsResult. */
    static final String REFUSED_PERMISSIONS = "dev.cranpose.refused_permissions";
    private static final int REQUEST_CAMERA = REQUEST_BASE + 0x100;
    static final int REQUEST_MICROPHONE = REQUEST_BASE + 0x300;
    private static final int FLAG_FOLDER = 1;
    private static final int FLAG_WRITABLE = 4;
    private static final int FLAG_SAVE = 8;
    private static final int FLAG_MULTIPLE = 16;

    /** A fixed-name probe used by {@link #cranposeFolderWritable}; created and
     * deleted immediately, and ignored by listings. */
    private static final String WRITABLE_PROBE_NAME = ".cranpose-write-probe";

    private long pendingToken;
    private CranposeAccessibilityProvider cranposeAccessibilityProvider;
    private final CranposeAccessibilityUpdates cranposeAccessibilityUpdates =
            new CranposeAccessibilityUpdates();
    private CranposeCamera cranposeCamera;
    private boolean cranposeCameraRequested;
    private boolean cranposeCameraPermissionPending;
    private volatile CranposeMedia cranposeMedia;
    /** How long a pause must last before the foreground service is asked for.
     * Launch-shaped pauses — a screen-off start that pauses without ever
     * resuming, an EMUI start that pauses and resumes together — get
     * {@code startForegroundService} accepted but the service never created,
     * and the framework then ends the process for the missing
     * {@code startForeground}. A real backgrounding outlives this delay, and
     * the delayed ask still lands inside the grace window Android grants an
     * app that just left the foreground. */
    private static final long BACKGROUND_SERVICE_ASK_DELAY_MS = 700;

    /** Background-service state, all of it confined to the UI thread: JNI
     * callers cross over in {@link #cranposeShowBackgroundWork}, and
     * {@link #onPause} reads on the UI thread, so an off-thread write would be
     * a data race. */
    private boolean cranposeBackgroundActive;
    private boolean cranposePaused;
    private boolean cranposeEverResumed;
    private final CranposeFirstComposition cranposeFirstComposition =
            new CranposeFirstComposition(this::runOnUiThread);
    private final Handler cranposeBackgroundServiceHandler = new Handler(Looper.getMainLooper());
    private final Runnable cranposeBackgroundServiceAsk = this::startCranposeBackgroundService;

    /** The work Cranpose keeps running off screen: {@code title} is what the
     * notification says, or null once every lease has ended; {@code permille}
     * is how far it is, or -1 when the work does not know. Called again for
     * each change of title or percent, so only the start of work asks for the
     * service. */
    public void cranposeShowBackgroundWork(String title, int permille) {
        runOnUiThread(() -> {
            boolean active = title != null;
            boolean started = active && !cranposeBackgroundActive;
            cranposeBackgroundActive = active;
            if (active) {
                CranposeBackgroundService.show(this, title, permille);
                if (started && cranposePaused) {
                    askForCranposeBackgroundService();
                }
            } else {
                cranposeBackgroundServiceHandler.removeCallbacks(cranposeBackgroundServiceAsk);
                CranposeBackgroundService.stop(this);
            }
        });
    }

    private void askForCranposeBackgroundService() {
        if (!cranposeEverResumed) {
            // A lifetime that never reached the foreground must not ask:
            // Android accepts the call, defers creating the service while the
            // screen is off, and ends the process when nothing calls
            // startForeground.
            return;
        }
        cranposeBackgroundServiceHandler.removeCallbacks(cranposeBackgroundServiceAsk);
        cranposeBackgroundServiceHandler.postDelayed(
                cranposeBackgroundServiceAsk, BACKGROUND_SERVICE_ASK_DELAY_MS);
    }

    private void startCranposeBackgroundService() {
        if (!cranposeBackgroundActive || !cranposePaused) {
            // The world moved while the ask waited: the work finished, or the
            // activity resumed. Starting now would leave a foreground service
            // with nothing to protect.
            return;
        }
        CranposeBackgroundService.start(this);
    }

    private CranposeCamera cranposeCamera() {
        if (cranposeCamera == null) {
            cranposeCamera = new CranposeCamera(this);
        }
        return cranposeCamera;
    }

    public boolean cranposeCameraHasPermission() {
        return checkSelfPermission(android.Manifest.permission.CAMERA)
                == android.content.pm.PackageManager.PERMISSION_GRANTED;
    }

    public void cranposeCameraStart() {
        runOnUiThread(() -> {
            cranposeCameraRequested = true;
            if (!cranposeCameraHasPermission()) {
                if (!cranposeCameraPermissionPending) {
                    cranposeCameraPermissionPending = true;
                    requestPermissions(new String[] {android.Manifest.permission.CAMERA}, REQUEST_CAMERA);
                }
                return;
            }
            resumeCranposeCamera();
        });
    }

    private void resumeCranposeCamera() {
        if (cranposeCameraRequested && !cranposePaused && cranposeCameraHasPermission()) {
            cranposeCamera().start();
        }
    }

    /** Asks for a still; it arrives through {@link CranposeCamera#onCameraStill}. */
    public void cranposeCameraRequestStill() {
        runOnUiThread(() -> cranposeCamera().takeStill());
    }

    public void cranposeCameraStop() {
        runOnUiThread(() -> {
            cranposeCameraRequested = false;
            if (cranposeCamera != null) {
                cranposeCamera.stop();
            }
        });
    }

    public String cranposeCameraLenses() {
        return cranposeCamera().lensList();
    }

    public String cranposeCameraLens() {
        return cranposeCamera().currentLens();
    }

    public boolean cranposeCameraUseLens(String id) {
        cranposeCamera().useLens(id);
        return id != null && id.equals(cranposeCamera().currentLens());
    }

    public boolean cranposeCameraHasFlash() {
        return cranposeCamera().hasFlash();
    }

    public boolean cranposeCameraSetFlash(int mode) {
        if (!cranposeCamera().hasFlash()) {
            return false;
        }
        cranposeCamera().setFlash(mode);
        return true;
    }

    /**
     * Synchronized because the transport calls in from the decode side as well
     * as from the UI thread: {@link #cranposeMediaRequestFocus()} answers on
     * whichever thread asked, and two of them must not each build a session.
     */
    private synchronized CranposeMedia cranposeMedia() {
        if (cranposeMedia == null) {
            cranposeMedia = new CranposeMedia(this);
        }
        return cranposeMedia;
    }

    /**
     * Takes audio focus for playback, reporting whether the broker granted it.
     * The decoder is Cranpose's own, so this is the whole of what Android is
     * asked for before a track starts.
     *
     * <p>Answered on the calling thread rather than posted: the caller needs
     * the verdict before it starts the stream.
     */
    public boolean cranposeMediaRequestFocus() {
        return cranposeMedia().requestFocus();
    }

    /** Each decoder owns focus until its corresponding close. */
    public boolean cranposePlayerRequestFocus() {
        return cranposeMedia().requestPlayerFocus();
    }

    /** An older decoder may release after a new one starts. */
    public void cranposePlayerAbandonFocus() {
        runOnUiThread(() -> {
            if (cranposeMedia != null) {
                cranposeMedia.abandonPlayerFocus();
            }
        });
    }

    /** Gives audio focus back once nothing is playing. */
    public void cranposeMediaAbandonFocus() {
        runOnUiThread(() -> {
            if (cranposeMedia != null) {
                cranposeMedia.abandonFocus();
            }
        });
    }

    /**
     * Publishes where playback is to the lock screen; see the session constants
     * on {@link CranposeMedia}. A duration of {@code -1} means the item has
     * none.
     */
    public void cranposeMediaSessionUpdate(int state, long positionMs, long durationMs,
            float speed) {
        runOnUiThread(() -> cranposeMedia().sessionUpdate(state, positionMs, durationMs, speed));
    }

    public void cranposeMediaSetMetadata(String title, String artist, String album, byte[] artwork) {
        android.graphics.Bitmap cover = artwork.length == 0 ? null
                : android.graphics.BitmapFactory.decodeByteArray(artwork, 0, artwork.length);
        runOnUiThread(() -> cranposeMedia().setMetadata(title, artist, album, cover));
    }

    private static native void nativeOnAccessibilityActivate(int virtualViewId);

    private static native void nativeOnAccessibilityCustomAction(int virtualViewId, int actionIndex);

    /** Reports the virtual view TalkBack focused, so app focus follows it. */
    private static native void nativeOnAccessibilityFocus(int virtualViewId);
    private static native void nativeOnAccessibilitySetProgress(int virtualViewId, float value);
    private static native void nativeOnAccessibilitySetText(int virtualViewId, String text);
    /**
     * Moves the caret of a text field, or picks a stretch of its text, with
     * the two ends in UTF-16 units and the anchor first; a negative end means
     * the end of the text.
     */
    private static native void nativeOnAccessibilitySetSelection(int virtualViewId, int start, int end);
    private static native void nativeOnAccessibilityExpand(int virtualViewId, boolean open);
    private static native void nativeOnAccessibilityLongClick(int virtualViewId);
    private static native void nativeOnAccessibilityDismiss(int virtualViewId);
    private static native void nativeOnAccessibilityScroll(int virtualViewId, boolean forward);
    private static native void nativeOnAccessibilityScrollToIndex(int virtualViewId, int index);
    /** Asks the app for every record again: an update named a control this host never received. */
    private static native void nativeOnAccessibilityTreeLost();
    /** A reader read the tree the provider holds, once a tree, or acted on it. */
    private static native void nativeOnAccessibilityRead();
    /**
     * Asks the app for its whole tree and waits until it queued one, for
     * {@code boundMs} at most.
     */
    private static native void nativeAwaitAccessibilityTree(int boundMs);

    private static native void nativeOnAccessibilityStateChanged(boolean enabled);
    private static native void nativeOnScreenReaderStateChanged(boolean running);
    private static native void nativeOnAccessibilityOptions(
            boolean reduceMotion, boolean increaseContrast, boolean boldText);

    private AccessibilityManager.AccessibilityStateChangeListener
            cranposeAccessibilityStateListener;
    private AccessibilityManager.TouchExplorationStateChangeListener
            cranposeScreenReaderListener;

    /**
     * Mirrors {@link AccessibilityManager}'s state into the native frame loop,
     * which skips the whole semantics snapshot/encode/publish pipeline while
     * no assistive technology is running. The host gets its provider as soon
     * as a service runs, so that the first read finds it.
     */
    private void trackAccessibilityState() {
        AccessibilityManager manager =
                (AccessibilityManager) getSystemService(Context.ACCESSIBILITY_SERVICE);
        if (manager == null) {
            return;
        }
        cranposeAccessibilityStateListener = this::onAccessibilityState;
        manager.addAccessibilityStateChangeListener(cranposeAccessibilityStateListener);
        onAccessibilityState(manager.isEnabled());
        cranposeScreenReaderListener = CranposeActivity::nativeOnScreenReaderStateChanged;
        manager.addTouchExplorationStateChangeListener(cranposeScreenReaderListener);
        nativeOnScreenReaderStateChanged(manager.isTouchExplorationEnabled());
    }

    private void onAccessibilityState(boolean enabled) {
        if (enabled) cranposeAccessibilityProvider();
        nativeOnAccessibilityStateChanged(enabled);
    }

    /**
     * Tells the framework what the person set under Settings, Accessibility:
     * animations off, high contrast text, bold text. The font size reaches the
     * framework through the configuration already. Read on create and on every
     * resume, since a person changes these in Settings and comes back.
     */
    private void reportAccessibilityOptions() {
        android.content.ContentResolver resolver = getContentResolver();
        boolean reduceMotion = android.provider.Settings.Global.getFloat(
                resolver, android.provider.Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f;
        boolean increaseContrast = android.provider.Settings.Secure.getInt(
                resolver, "high_text_contrast_enabled", 0) == 1;
        boolean boldText = android.os.Build.VERSION.SDK_INT >= 31
                && getResources().getConfiguration().fontWeightAdjustment >= 300;
        nativeOnAccessibilityOptions(reduceMotion, increaseContrast, boldText);
    }

    /**
     * Reads text out on TalkBack without moving its cursor. The app asks for this
     * through Cranpose's announcer, and a live region whose text changed arrives
     * here too: Android reads a live region set on a virtual view only through
     * its host view.
     */
    public void cranposeAnnounceForAccessibility(String text) {
        if (text == null || text.isEmpty()) {
            return;
        }
        runOnUiThread(() -> getWindow().getDecorView().announceForAccessibility(text));
    }

    /** An array of at least {@code length} bytes for the app's next update. */
    public byte[] cranposeAccessibilityBuffer(int length) {
        return cranposeAccessibilityUpdates.buffer(length);
    }

    /**
     * Publishes Cranpose's semantic tree through Android's native virtual-view
     * API. The first {@code length} bytes of {@code update} hold, as
     * little-endian ints, the count of virtual ids and every id in tree
     * order, then the count of move numbers and {@code id, left, top, right,
     * bottom} runs for the controls that only moved, then the records of the
     * controls that are new or say something else; every other control keeps
     * what it had. An update that is not {@code whole} holds the focused
     * control alone: no service has read the tree yet.
     */
    public void cranposeUpdateAccessibilityElements(byte[] update, int length, boolean whole) {
        cranposeAccessibilityUpdates.add(update, length, whole);
        // Read inside the posted task: the caller is the native frame loop,
        // whose budget the reading must not consume; the UI thread is idle in
        // this architecture.
        runOnUiThread(() -> cranposeAccessibilityProvider().readUpdates());
    }

    /** The provider of the virtual views, made with the first call. */
    private CranposeAccessibilityProvider cranposeAccessibilityProvider() {
        if (cranposeAccessibilityProvider == null) {
            View host = getWindow().getDecorView();
            cranposeAccessibilityProvider =
                    new CranposeAccessibilityProvider(host, cranposeAccessibilityUpdates);
            host.setFocusable(true);
            host.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_YES);
            host.setAccessibilityDelegate(new View.AccessibilityDelegate() {
                @Override
                public AccessibilityNodeProvider getAccessibilityNodeProvider(View ignored) {
                    return cranposeAccessibilityProvider;
                }
            });
        }
        return cranposeAccessibilityProvider;
    }

    /**
     * How long after the accessibility bridge first publishes its whole tree
     * the Java heap is collected once. Mirroring the tree is this host's one
     * stream of Java allocation, and the heap it grows to by then stays
     * resident in a foreground process: on the Mate 20 X, workspace quotes
     * held 22 MB of Java heap PSS at 30 s with 1.5 MB live, and one
     * collection brought it to 2 MB for the rest of the run.
     */
    private static final long ACCESSIBILITY_STARTUP_GC_DELAY_MS = 3000;

    /**
     * How long a service's first read waits for the app's tree. Android gives
     * the service 5 seconds for a read and the app 5 seconds for a touch.
     */
    private static final int ACCESSIBILITY_TREE_BOUND_MS = 500;

    private static void collectStartupGarbage() {
        new Thread(Runtime.getRuntime()::gc, "cranpose-heap-gc").start();
    }

    /**
     * First id handed to a custom action. Custom action ids only have to avoid
     * the framework's standard actions, which are bit flags well below this;
     * androidx solves the same problem by using R.id values, which live in the
     * app's 0x7f resource space, so this starts there too.
     */
    private static final int ACCESSIBILITY_CUSTOM_ACTION_BASE = 0x7f000000;

    /** The custom actions of every control that has none. */
    private static final String[] NO_ACTIONS = new String[0];

    private static boolean flag(ByteBuffer in) {
        return in.getInt() != 0;
    }

    /**
     * Reads one text field: its UTF-8 length and bytes. Returns
     * {@code current} when the bytes spell it, so a control resent for
     * another field keeps its strings instead of allocating equal ones.
     */
    private static String text(ByteBuffer in, String current) {
        int length = in.getInt();
        if (length == 0) return "";
        int start = in.arrayOffset() + in.position();
        in.position(in.position() + length);
        if (current != null && spells(in.array(), start, length, current)) return current;
        return new String(in.array(), start, length, StandardCharsets.UTF_8);
    }

    /** Whether {@code bytes[start, start + length)} is the UTF-8 encoding of {@code text}. */
    private static boolean spells(byte[] bytes, int start, int length, String text) {
        int at = start;
        int end = start + length;
        for (int i = 0; i < text.length(); i++) {
            int c = text.charAt(i);
            if (Character.isHighSurrogate((char) c) && i + 1 < text.length()
                    && Character.isLowSurrogate(text.charAt(i + 1))) {
                c = Character.toCodePoint((char) c, text.charAt(++i));
            }
            if (c < 0x80) {
                if (at >= end || bytes[at++] != (byte) c) return false;
            } else if (c < 0x800) {
                if (end - at < 2 || bytes[at++] != (byte) (0xC0 | c >> 6)
                        || bytes[at++] != (byte) (0x80 | (c & 0x3F))) return false;
            } else if (c < 0x10000) {
                if (end - at < 3 || bytes[at++] != (byte) (0xE0 | c >> 12)
                        || bytes[at++] != (byte) (0x80 | (c >> 6 & 0x3F))
                        || bytes[at++] != (byte) (0x80 | (c & 0x3F))) return false;
            } else {
                if (end - at < 4 || bytes[at++] != (byte) (0xF0 | c >> 18)
                        || bytes[at++] != (byte) (0x80 | (c >> 12 & 0x3F))
                        || bytes[at++] != (byte) (0x80 | (c >> 6 & 0x3F))
                        || bytes[at++] != (byte) (0x80 | (c & 0x3F))) return false;
            }
        }
        return at == end;
    }

    /**
     * Reads a control's custom actions: their count and labels. The labels
     * go into {@code current} when it holds as many.
     */
    private static String[] actions(ByteBuffer in, String[] current) {
        int count = in.getInt();
        if (count < 0 || count > in.remaining()) {
            throw new IllegalArgumentException("action count " + count);
        }
        if (count == 0) return NO_ACTIONS;
        String[] labels = current.length == count ? current : new String[count];
        for (int i = 0; i < count; i++) {
            labels[i] = text(in, labels[i]);
        }
        return labels;
    }

    private static final class CranposeAccessibilityElement {
        int id;
        int role;
        /** Moved in place when the app reports that only the bounds changed. */
        final Rect bounds = new Rect();
        float centerX;
        float centerY;
        boolean clickable;
        String label = "";
        String value = "";
        String stateDescription = "";
        String clickLabel = "";
        /** -1 when the app said nothing, otherwise 0 or 1. */
        int selected;
        int toggled;
        boolean enabled;
        String[] customActions = NO_ACTIONS;
        boolean focusable;
        boolean focused;
        /** Whether a screen reader may move this control's value. */
        boolean adjustable;
        float progressCurrent;
        float progressMin;
        float progressMax;
        /** Whether a reader can page this container, and which way. */
        boolean scrollable;
        boolean canScrollForward;
        boolean canScrollBackward;
        /** The virtual id of the scroll container above this control, or -1. */
        int scrollParent;
        int collectionRows;
        int collectionColumns;
        /** Whether the update that delivered this record says it now reads differently. */
        boolean changed;
        int itemRow;
        int itemColumn;
        String paneTitle = "";
        String error = "";
        /** Compose's hintText: what using the control does, read after the rest. */
        String hintText = "";
        boolean password;
        int expanded;
        /**
         * Compose's onLongClick(label = …), or empty when the control takes
         * no long press. TalkBack reads "double tap and hold to <label>",
         * which is the only way a blind user reaches a long press.
         */
        String longClickLabel = "";
        /** Whether the app said what this control does when a reader sends it away. */
        boolean dismissable;
        /** Whether a screen reader may ask this list for the row at an index. */
        boolean scrollToIndex;
        /**
         * The two ends of a text field's selection in UTF-16 units of its
         * value, the anchor first, or -1 and -1 for a control with no caret.
         */
        int selectionStart;
        int selectionEnd;
        /**
         * The view id resource name UI Automator finds this control by:
         * its test tag under Compose's testTagsAsResourceId, or empty.
         */
        String resourceName = "";
        /** The update whose tree last held this control. */
        int update;

        /**
         * Reads one record of android_accessibility_wire.rs over this
         * control: numbers and flags as little-endian ints, fractions as
         * little-endian floats, text as its UTF-8 length and bytes, and
         * custom actions as their count and labels. Text that did not change
         * keeps its string.
         */
        void read(ByteBuffer in) {
            id = in.getInt();
            role = in.getInt();
            bounds.set(in.getInt(), in.getInt(), in.getInt(), in.getInt());
            centerX = in.getFloat();
            centerY = in.getFloat();
            clickable = flag(in);
            label = text(in, label);
            value = text(in, value);
            stateDescription = text(in, stateDescription);
            clickLabel = text(in, clickLabel);
            selected = in.getInt();
            toggled = in.getInt();
            enabled = flag(in);
            customActions = actions(in, customActions);
            focusable = flag(in);
            focused = flag(in);
            adjustable = flag(in);
            progressCurrent = in.getFloat();
            progressMin = in.getFloat();
            progressMax = in.getFloat();
            scrollable = flag(in);
            canScrollForward = flag(in);
            canScrollBackward = flag(in);
            scrollParent = in.getInt();
            collectionRows = in.getInt();
            collectionColumns = in.getInt();
            changed = flag(in);
            itemRow = in.getInt();
            itemColumn = in.getInt();
            paneTitle = text(in, paneTitle);
            error = text(in, error);
            password = flag(in);
            expanded = in.getInt();
            longClickLabel = text(in, longClickLabel);
            dismissable = flag(in);
            scrollToIndex = flag(in);
            selectionStart = in.getInt();
            selectionEnd = in.getInt();
            hintText = text(in, hintText);
            resourceName = text(in, resourceName);
        }

        /**
         * The text a reader walks by character, word or line: what a field
         * holds, or the words of anything else.
         */
        String traversableText() {
            return editsText() ? value : label;
        }

        /**
         * The widget class TalkBack reads the trailing noun from ("radio
         * button", "switch"). Cranpose's role codes are assigned in
         * android_accessibility_wire.rs.
         */
        String className() {
            switch (role) {
                case 1: return "android.widget.Button";
                case 3: return "android.widget.EditText";
                case 4: return "android.widget.CheckBox";
                case 5: return "android.widget.Switch";
                case 6: return "android.widget.RadioButton";
                case 7: return "android.widget.TabWidget";
                case 8: return "android.widget.ImageView";
                case 11: return "android.widget.Spinner";
                case 12: return "android.widget.NumberPicker";
                case 14: return "android.widget.EditText";
                case 15: return "android.widget.ProgressBar";
                case 16: return "android.widget.ToggleButton";
                case 18: return "android.widget.Toolbar";
                case 22: return "android.widget.ListView";
                case 24: return "android.widget.RadioGroup";
                default: return "android.widget.TextView";
            }
        }

        /**
         * The word TalkBack says after the name for a role no widget class
         * carries, through the role description every service reads, or null
         * when the class already says it.
         */
        String roleDescription() {
            switch (role) {
                case 13: return "link";
                case 14: return "search field";
                case 17: return "alert";
                case 19: return "menu";
                case 20: return "menu item";
                case 21: return "tab bar";
                case 23: return "list item";
                default: return null;
            }
        }

        /** Roles that TalkBack announces an on/off state for. */
        boolean isCheckable() {
            return role == 4 || role == 5 || role == 6 || role == 16;
        }

        /** Whether a reader types into this control: a text field or a search field. */
        boolean editsText() {
            return editsText(role);
        }

        static boolean editsText(int role) {
            return role == 3 || role == 14;
        }

        /** A list or a grid. Zero rows and columns mean none, -1 a count nobody can tell. */
        boolean isCollection() {
            return collectionRows != 0 || collectionColumns != 0;
        }

        /** A container a reader walks into rather than stops on, named by its role. */
        boolean isNamedContainer() {
            return role == 10 || role == 18 || role == 19 || role == 21 || role == 22 || role == 24;
        }
    }

    @SuppressWarnings("deprecation")
    private static final class CranposeAccessibilityProvider extends AccessibilityNodeProvider {
        private static final int HOST_ID = View.NO_ID;
        private final View host;
        private final CranposeAccessibilityUpdates queued;
        private ArrayList<CranposeAccessibilityElement> elements = new ArrayList<>();
        /** Whether {@link #elements} hold the whole tree, or the focused control alone. */
        private boolean whole;
        private boolean wasWhole;
        /**
         * Whether an event is on its way: the view root reads the control that
         * takes accessibility focus, and that is no read of a service.
         */
        private boolean sending;
        private int focusedId = HOST_ID;
        /**
         * Whether a read of, or an action on, the tree the provider holds was
         * reported: the app publishes changes quickly while a reader is in
         * use, and less often while its trees go unread, as they do under a
         * service that never reads window content.
         */
        private boolean readReported;
        /**
         * Where a reader's move by character, word or line left its cursor in
         * the text of a control, by virtual id, until the app catches up or
         * the cursor leaves the control. Compose keeps the same place as its
         * accessibility cursor position.
         */
        private final HashMap<Integer, Integer> cursors = new HashMap<>();
        /**
         * The controls by virtual id, and the ids of each container's
         * children in order, indexed with every tree, so a reader walking the
         * tree finds a node and its children without scanning every control.
         */
        private final SparseArray<CranposeAccessibilityElement> byId = new SparseArray<>();
        private final SparseArray<int[]> childIds = new SparseArray<>();
        private final SparseIntArray childCounts = new SparseIntArray();
        /**
         * The list the next tree is built in, and the controls that left a
         * tree, read over again by the controls that join a later one. An
         * update with resent records, as a scrolling list sends each time,
         * then allocates only the strings that changed: the Java heap a
         * foreground process grows stays resident.
         */
        private ArrayList<CranposeAccessibilityElement> nextElements = new ArrayList<>();
        private final ArrayList<CranposeAccessibilityElement> spare = new ArrayList<>();
        private int updates;
        /** What the focused text fields held before the update now applied. */
        private final ArrayList<TextBefore> textBefore = new ArrayList<>();

        private static final class TextBefore {
            final CranposeAccessibilityElement element;
            final String value;
            final int selectionStart;
            final int selectionEnd;

            TextBefore(CranposeAccessibilityElement element) {
                this.element = element;
                this.value = element.value;
                this.selectionStart = element.selectionStart;
                this.selectionEnd = element.selectionEnd;
            }
        }

        CranposeAccessibilityProvider(View host, CranposeAccessibilityUpdates queued) {
            this.host = host;
            this.queued = queued;
        }

        /** Takes in the updates that the app has queued. */
        void readUpdates() {
            boolean complete = true;
            for (CranposeAccessibilityUpdates.Update next = queued.next(); next != null;
                    next = queued.next()) {
                try {
                    complete &= update(next.message, next.length, next.whole);
                } finally {
                    queued.read(next);
                }
            }
            if (!complete) nativeOnAccessibilityTreeLost();
        }

        /**
         * Gets the whole tree for a service that reads while this host holds
         * the focused control alone. When the app does not answer in time, the
         * service finds the host without controls and the tree follows with
         * an event, after which services read again.
         */
        private void wantWholeTree() {
            if (whole || sending) return;
            readUpdates();
            if (whole) return;
            nativeAwaitAccessibilityTree(ACCESSIBILITY_TREE_BOUND_MS);
            readUpdates();
        }

        /**
         * Rebuilds the tree from the first {@code length} bytes of {@code
         * update}: the ids in tree order, the bounds of the controls that
         * only moved, then the records of the controls the app resent, each
         * read over the control it held. Returns false when an id has no
         * control here or the update is cut short, so the app sends every
         * record again.
         */
        boolean update(byte[] update, int length, boolean whole) {
            // byId holds the tree the reader has; the resent controls are
            // read over theirs in it, and indexing the next tree rebuilds it.
            for (CranposeAccessibilityElement element : elements) element.changed = false;
            textBefore.clear();
            ByteBuffer in = ByteBuffer.wrap(update, 0, length).order(ByteOrder.LITTLE_ENDIAN);
            int ids;
            int order;
            try {
                ids = in.getInt();
                order = in.position();
                if (ids < 0) return false;
                in.position(order + 4 * ids);
                int moves = in.getInt();
                if (moves < 0) return false;
                int movesEnd = in.position() + 4 * moves;
                for (int index = 0; index + 4 < moves; index += 5) {
                    CranposeAccessibilityElement element = byId.get(in.getInt());
                    int left = in.getInt();
                    int top = in.getInt();
                    int right = in.getInt();
                    int bottom = in.getInt();
                    if (element != null) element.bounds.set(left, top, right, bottom);
                }
                in.position(movesEnd);
            } catch (RuntimeException cutShort) {
                return false;
            }
            boolean complete = readRecords(in);
            updates++;
            ArrayList<CranposeAccessibilityElement> next = nextElements;
            next.clear();
            for (int index = 0; index < ids; index++) {
                CranposeAccessibilityElement element = byId.get(in.getInt(order + 4 * index));
                if (element == null) {
                    complete = false;
                } else {
                    element.update = updates;
                    next.add(element);
                }
            }
            for (CranposeAccessibilityElement element : elements) {
                if (element.update != updates && spare.size() < next.size()) spare.add(element);
            }
            nextElements = elements;
            this.whole = whole;
            if (whole && !wasWhole) {
                wasWhole = true;
                host.postDelayed(CranposeActivity::collectStartupGarbage,
                        ACCESSIBILITY_STARTUP_GC_DELAY_MS);
            }
            setElements(next);
            return complete;
        }

        /**
         * Reads each record left in {@code in} over the control with its id,
         * or over a spare one that then takes the id. Returns false when a
         * record is cut short.
         */
        private boolean readRecords(ByteBuffer in) {
            try {
                while (in.hasRemaining()) {
                    int id = in.getInt(in.position());
                    CranposeAccessibilityElement element = byId.get(id);
                    if (element != null) {
                        if (CranposeAccessibilityElement.editsText(in.getInt(in.position() + 4))) {
                            textBefore.add(new TextBefore(element));
                        }
                        element.read(in);
                        continue;
                    }
                    element = spare.isEmpty()
                            ? new CranposeAccessibilityElement()
                            : spare.remove(spare.size() - 1);
                    element.read(in);
                    byId.put(id, element);
                }
            } catch (RuntimeException cutShort) {
                // A payload cut short must not make the host Activity
                // inaccessible: the app sends every record again.
                return false;
            }
            return true;
        }

        void setElements(ArrayList<CranposeAccessibilityElement> elements) {
            this.elements = elements;
            readReported = false;
            indexElements();
            // One event for the whole tree, as a window coalesces its views'
            // changes: a service drops what it cached beneath the host and
            // asks again for what it needs.
            AccessibilityEvent changed = AccessibilityEvent.obtain(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED);
            changed.setContentChangeTypes(AccessibilityEvent.CONTENT_CHANGE_TYPE_SUBTREE);
            send(HOST_ID, changed);
            followAppFocus();
            announceChanges();
            announceTextChanges();
        }

        /**
         * Tells TalkBack what a focused field's text became and where its
         * caret went, the events a native EditText sends, so a reader speaks
         * the text that was typed or removed and the character the caret
         * crossed.
         */
        private void announceTextChanges() {
            for (TextBefore before : textBefore) {
                CranposeAccessibilityElement element = before.element;
                if (element.update != updates || !element.editsText() || !element.focused) continue;
                if (!before.value.equals(element.value)) {
                    cursors.remove(element.id);
                    int prefix = commonPrefix(before.value, element.value);
                    int suffix = commonSuffix(before.value, element.value, prefix);
                    AccessibilityEvent event = AccessibilityEvent.obtain(AccessibilityEvent.TYPE_VIEW_TEXT_CHANGED);
                    event.setFromIndex(prefix);
                    event.setRemovedCount(before.value.length() - prefix - suffix);
                    event.setAddedCount(element.value.length() - prefix - suffix);
                    event.setBeforeText(before.value);
                    event.getText().add(element.value);
                    send(element.id, event);
                }
                if (before.selectionStart != element.selectionStart
                        || before.selectionEnd != element.selectionEnd) {
                    Integer moved = cursors.get(element.id);
                    if (moved != null && moved == element.selectionEnd) cursors.remove(element.id);
                    AccessibilityEvent event = AccessibilityEvent.obtain(AccessibilityEvent.TYPE_VIEW_TEXT_SELECTION_CHANGED);
                    event.setFromIndex(Math.min(element.selectionStart, element.selectionEnd));
                    event.setToIndex(Math.max(element.selectionStart, element.selectionEnd));
                    event.setItemCount(element.value.length());
                    event.getText().add(element.value);
                    send(element.id, event);
                }
            }
        }

        private static int commonPrefix(String before, String after) {
            int shared = 0;
            int limit = Math.min(before.length(), after.length());
            while (shared < limit && before.charAt(shared) == after.charAt(shared)) shared++;
            return shared;
        }

        private static int commonSuffix(String before, String after, int prefix) {
            int shared = 0;
            while (shared < before.length() - prefix && shared < after.length() - prefix
                    && before.charAt(before.length() - 1 - shared)
                            == after.charAt(after.length() - 1 - shared)) {
                shared++;
            }
            return shared;
        }

        /**
         * Moves the TalkBack cursor onto the control the app focused, so a
         * focus move from a keyboard or from the app itself reaches the
         * reader. A move the reader made itself is already where it belongs.
         */
        private void followAppFocus() {
            for (CranposeAccessibilityElement element : elements) {
                if (!element.focused) continue;
                if (element.id == focusedId) return;
                focusedId = element.id;
                sendEvent(element.id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED);
                return;
            }
        }

        /**
         * Tells TalkBack the control under its cursor now says something
         * else, so it is spoken again: a toggle that flipped, a counter that
         * moved on, a value a reader just set. The other controls that
         * changed reach every service through the subtree change on the
         * host, one event instead of one each.
         */
        private void announceChanges() {
            CranposeAccessibilityElement focused = find(focusedId);
            if (focused == null || !focused.changed) return;
            AccessibilityEvent event = AccessibilityEvent.obtain(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED);
            event.setContentChangeTypes(AccessibilityEvent.CONTENT_CHANGE_TYPE_CONTENT_DESCRIPTION
                    | AccessibilityEvent.CONTENT_CHANGE_TYPE_TEXT
                    | AccessibilityEvent.CONTENT_CHANGE_TYPE_STATE_DESCRIPTION);
            send(focused.id, event);
        }

        private void noteRead() {
            if (sending) return;
            wantWholeTree();
            if (!readReported) noteUse();
        }

        /** Reports every action: the screen it changes publishes at once. */
        private void noteUse() {
            readReported = true;
            nativeOnAccessibilityRead();
        }

        @Override
        public List<AccessibilityNodeInfo> findAccessibilityNodeInfosByText(String text, int virtualViewId) {
            noteRead();
            ArrayList<AccessibilityNodeInfo> matches = new ArrayList<>();
            if (text == null) return matches;
            String query = text.toLowerCase(Locale.ROOT);
            for (CranposeAccessibilityElement element : elements) {
                boolean named = element.label.toLowerCase(Locale.ROOT).contains(query);
                boolean valued = !element.password && element.editsText()
                        && element.value.toLowerCase(Locale.ROOT).contains(query);
                if ((named || valued) && isInSubtree(element, virtualViewId)) {
                    matches.add(createAccessibilityNodeInfo(element.id));
                }
            }
            return matches;
        }

        private boolean isInSubtree(CranposeAccessibilityElement element, int rootId) {
            if (rootId == HOST_ID) return true;
            for (int depth = 0; element != null && depth < elements.size(); depth++) {
                if (element.id == rootId) return true;
                element = find(element.scrollParent);
            }
            return false;
        }

        @Override
        public AccessibilityNodeInfo createAccessibilityNodeInfo(int virtualViewId) {
            noteRead();
            if (virtualViewId == HOST_ID) {
                AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(host);
                info.setClassName(CranposeActivity.class.getName());
                info.setPackageName(host.getContext().getPackageName());
                int[] corner = new int[2];
                host.getLocationOnScreen(corner);
                info.setBoundsInScreen(new Rect(corner[0], corner[1],
                        corner[0] + host.getWidth(), corner[1] + host.getHeight()));
                info.setEnabled(host.isEnabled());
                info.setVisibleToUser(host.isShown());
                if (!whole) return info;
                for (CranposeAccessibilityElement element : elements) {
                    if (element.scrollParent < 0) info.addChild(host, element.id);
                }
                return info;
            }
            CranposeAccessibilityElement element = find(virtualViewId);
            if (element == null) return null;
            AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain();
            info.setSource(host, element.id);
            // A row sits under its list, so TalkBack's page gesture on the row
            // reaches the list, and the list itself, with no text, is a
            // container the cursor walks through rather than stops on.
            if (element.scrollParent >= 0) {
                info.setParent(host, element.scrollParent);
            } else {
                info.setParent(host);
            }
            boolean container = element.scrollable || element.isCollection()
                    || element.isNamedContainer();
            int[] children = childIds.get(element.id);
            if (children != null) {
                for (int child : children) info.addChild(host, child);
            }
            info.setPackageName(host.getContext().getPackageName());
            info.setEnabled(element.enabled);
            info.setVisibleToUser(true);
            boolean pane = !element.paneTitle.isEmpty();
            info.setFocusable(!(container || pane) || !element.label.isEmpty());
            info.setAccessibilityFocused(focusedId == element.id);
            info.setFocused(element.focused);
            if (element.focusable) info.addAction(AccessibilityNodeInfo.ACTION_FOCUS);
            // A slider or a dial: TalkBack reads the value and offers its own
            // way to move it, which is the only way a blind user can set one.
            if (element.scrollable) {
                info.setScrollable(true);
                if (element.canScrollForward) info.addAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD);
                if (element.canScrollBackward) info.addAction(AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD);
            }
            if (element.scrollToIndex && Build.VERSION.SDK_INT >= 23) {
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_TO_POSITION);
            }
            if (element.isCollection()) {
                info.setCollectionInfo(AccessibilityNodeInfo.CollectionInfo.obtain(
                        element.collectionRows, element.collectionColumns, false));
            }
            if (element.itemRow >= 0 || element.itemColumn >= 0) {
                info.setCollectionItemInfo(AccessibilityNodeInfo.CollectionItemInfo.obtain(
                        element.itemRow, 1, element.itemColumn, 1, false));
            }
            if (element.adjustable || (element.role == 15 && element.progressMax > element.progressMin)) {
                info.setRangeInfo(AccessibilityNodeInfo.RangeInfo.obtain(
                        AccessibilityNodeInfo.RangeInfo.RANGE_TYPE_FLOAT,
                        element.progressMin, element.progressMax, element.progressCurrent));
                if (element.adjustable && element.enabled && Build.VERSION.SDK_INT >= 24) {
                    info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_PROGRESS);
                }
            }
            info.setContentDescription(element.label);
            info.setClassName(element.className());
            String roleDescription = element.roleDescription();
            if (roleDescription != null) {
                info.getExtras().putCharSequence("AccessibilityNodeInfo.roleDescription", roleDescription);
            }
            if (element.editsText()) {
                info.setEditable(true);
                info.setText(element.value);
                info.setMultiLine(element.value.contains("\n"));
                if (element.selectionStart >= 0 && element.selectionEnd >= 0) {
                    info.setTextSelection(
                            Math.min(element.selectionStart, element.selectionEnd),
                            Math.max(element.selectionStart, element.selectionEnd));
                }
                info.addAction(AccessibilityNodeInfo.ACTION_SET_TEXT);
                info.addAction(AccessibilityNodeInfo.ACTION_SET_SELECTION);
            }
            if (!element.traversableText().isEmpty()) {
                info.setMovementGranularities(AccessibilityNodeInfo.MOVEMENT_GRANULARITY_CHARACTER
                        | AccessibilityNodeInfo.MOVEMENT_GRANULARITY_WORD
                        | AccessibilityNodeInfo.MOVEMENT_GRANULARITY_LINE
                        | AccessibilityNodeInfo.MOVEMENT_GRANULARITY_PARAGRAPH);
                info.addAction(AccessibilityNodeInfo.ACTION_NEXT_AT_MOVEMENT_GRANULARITY);
                info.addAction(AccessibilityNodeInfo.ACTION_PREVIOUS_AT_MOVEMENT_GRANULARITY);
            }
            if (element.role == 9 && Build.VERSION.SDK_INT >= 28) info.setHeading(true);
            if (element.password) info.setPassword(true);
            if (element.expanded >= 0) {
                info.addAction(element.expanded == 1
                        ? AccessibilityNodeInfo.ACTION_COLLAPSE
                        : AccessibilityNodeInfo.ACTION_EXPAND);
            }
            if (element.dismissable) info.addAction(AccessibilityNodeInfo.ACTION_DISMISS);
            if (Build.VERSION.SDK_INT >= 28 && !element.paneTitle.isEmpty()) info.setPaneTitle(element.paneTitle);
            if (!element.error.isEmpty()) {
                info.setContentInvalid(true);
                info.setError(element.error);
            }
            if (Build.VERSION.SDK_INT >= 26 && !element.hintText.isEmpty()) {
                info.setHintText(element.hintText);
            }
            if (!element.resourceName.isEmpty()) info.setViewIdResourceName(element.resourceName);
            // Compose's stateDescription. TalkBack speaks it after the label
            // and, unlike the label, re-speaks it on its own when only the
            // state changed — which is what makes a settings toggle usable.
            if (Build.VERSION.SDK_INT >= 30 && !element.stateDescription.isEmpty()) {
                info.setStateDescription(element.stateDescription);
            }
            if (element.isCheckable()) {
                info.setCheckable(true);
                // 2 is partly checked, which Android 16 can say itself.
                if (element.toggled == 2 && Build.VERSION.SDK_INT >= 36) {
                    info.setChecked(AccessibilityNodeInfo.CHECKED_STATE_PARTIAL);
                } else {
                    info.setChecked(element.toggled == 1);
                }
            }
            if (element.selected >= 0 && element.role != 6) info.setSelected(element.selected == 1);
            info.setBoundsInParent(element.bounds);
            int[] location = new int[2];
            host.getLocationOnScreen(location);
            Rect screen = new Rect(element.bounds);
            screen.offset(location[0], location[1]);
            info.setBoundsInScreen(screen);
            info.setClickable(element.clickable);
            if (element.clickable) {
                // A labelled click is Compose's onClick(label = …): TalkBack
                // reads "double tap to <label>" instead of the generic
                // "double tap to activate".
                if (element.clickLabel.isEmpty()) {
                    info.addAction(AccessibilityNodeInfo.ACTION_CLICK);
                } else {
                    info.addAction(new AccessibilityNodeInfo.AccessibilityAction(
                            AccessibilityNodeInfo.ACTION_CLICK, element.clickLabel));
                }
            }
            if (!element.longClickLabel.isEmpty()) {
                info.setLongClickable(true);
                info.addAction(new AccessibilityNodeInfo.AccessibilityAction(
                        AccessibilityNodeInfo.ACTION_LONG_CLICK, element.longClickLabel));
            }
            for (int i = 0; i < element.customActions.length; i++) {
                info.addAction(new AccessibilityNodeInfo.AccessibilityAction(
                        ACCESSIBILITY_CUSTOM_ACTION_BASE + i, element.customActions[i]));
            }
            if (!element.enabled) {
                for (AccessibilityNodeInfo.AccessibilityAction action : new ArrayList<>(info.getActionList())) {
                    info.removeAction(action);
                }
                info.setClickable(false);
                info.setLongClickable(false);
            }
            if (Build.VERSION.SDK_INT >= 23) {
                info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SHOW_ON_SCREEN);
            }
            info.addAction(focusedId == element.id
                    ? AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS
                    : AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS);
            return info;
        }

        @Override
        public boolean performAction(int virtualViewId, int action, Bundle arguments) {
            wantWholeTree();
            noteUse();
            CranposeAccessibilityElement element = find(virtualViewId);
            if (element == null) return false;
            boolean showOnScreen = Build.VERSION.SDK_INT >= 23
                    && action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SHOW_ON_SCREEN.getId();
            if (!element.enabled
                    && !showOnScreen
                    && action != AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS
                    && action != AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS) return false;
            if (showOnScreen) {
                nativeOnAccessibilityFocus(element.id);
                return true;
            }
            if (action == AccessibilityNodeInfo.ACTION_CLICK && element.clickable) {
                nativeOnAccessibilityActivate(element.id);
                sendEvent(element.id, AccessibilityEvent.TYPE_VIEW_CLICKED);
                return true;
            }
            if (action == AccessibilityNodeInfo.ACTION_LONG_CLICK
                    && !element.longClickLabel.isEmpty()) {
                nativeOnAccessibilityLongClick(element.id);
                sendEvent(element.id, AccessibilityEvent.TYPE_VIEW_LONG_CLICKED);
                return true;
            }
            int customIndex = action - ACCESSIBILITY_CUSTOM_ACTION_BASE;
            if (customIndex >= 0 && customIndex < element.customActions.length) {
                // Only the identity crosses back; the handler is resolved on
                // the frame loop against the live semantics tree, so a stale
                // published snapshot cannot run a stale closure.
                nativeOnAccessibilityCustomAction(element.id, customIndex);
                return true;
            }
            if (action == AccessibilityNodeInfo.ACTION_NEXT_AT_MOVEMENT_GRANULARITY
                    || action == AccessibilityNodeInfo.ACTION_PREVIOUS_AT_MOVEMENT_GRANULARITY) {
                return traverse(element, arguments, action);
            }
            if (element.editsText() && action == AccessibilityNodeInfo.ACTION_SET_SELECTION) {
                int start = arguments == null ? -1
                        : arguments.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, -1);
                int end = arguments == null ? -1
                        : arguments.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, -1);
                cursors.remove(element.id);
                nativeOnAccessibilitySetSelection(element.id, start, end);
                return true;
            }
            if (action == AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS) {
                focusedId = element.id;
                cursors.clear();
                sendEvent(element.id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED);
                nativeOnAccessibilityFocus(element.id);
                return true;
            }
            if (action == AccessibilityNodeInfo.ACTION_FOCUS && element.focusable) {
                nativeOnAccessibilityFocus(element.id);
                return true;
            }
            if (element.scrollable && (action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD
                    || action == AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD)) {
                nativeOnAccessibilityScroll(element.id,
                        action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD);
                return true;
            }
            if (Build.VERSION.SDK_INT >= 24 && element.adjustable && arguments != null
                    && action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_PROGRESS.getId()) {
                float value = arguments.getFloat(
                        AccessibilityNodeInfo.ACTION_ARGUMENT_PROGRESS_VALUE,
                        element.progressCurrent);
                nativeOnAccessibilitySetProgress(element.id, value);
                return true;
            }
            if (element.editsText() && action == AccessibilityNodeInfo.ACTION_SET_TEXT) {
                CharSequence text = arguments == null ? null
                        : arguments.getCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE);
                nativeOnAccessibilitySetText(element.id, text == null ? "" : text.toString());
                return true;
            }
            if (Build.VERSION.SDK_INT >= 23 && element.scrollToIndex && arguments != null
                    && action == AccessibilityNodeInfo.AccessibilityAction
                            .ACTION_SCROLL_TO_POSITION.getId()) {
                int row = rowArgument(arguments);
                if (row < 0) return false;
                nativeOnAccessibilityScrollToIndex(element.id, row);
                return true;
            }
            if (element.expanded >= 0 && (action == AccessibilityNodeInfo.ACTION_EXPAND
                    || action == AccessibilityNodeInfo.ACTION_COLLAPSE)) {
                nativeOnAccessibilityExpand(element.id,
                        action == AccessibilityNodeInfo.ACTION_EXPAND);
                return true;
            }
            if (element.dismissable && action == AccessibilityNodeInfo.ACTION_DISMISS) {
                nativeOnAccessibilityDismiss(element.id);
                return true;
            }
            if (action == AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS) {
                focusedId = HOST_ID;
                sendEvent(element.id, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
                return true;
            }
            return false;
        }

        /**
         * The row a screen reader named through ACTION_SCROLL_TO_POSITION. A
         * list that runs down the screen holds its rows in one column and a
         * list that runs across holds them in one row, so whichever argument
         * the service filled in is the row, and -1 means neither.
         */
        private static int rowArgument(Bundle arguments) {
            int row = arguments.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_ROW_INT, -1);
            if (row >= 0) return row;
            return arguments.getInt(AccessibilityNodeInfo.ACTION_ARGUMENT_COLUMN_INT, -1);
        }

        /**
         * Where the reader's cursor sits in the text of a control: the place
         * the last move left, else the caret of a field, else nowhere.
         */
        private int cursorOf(CranposeAccessibilityElement element) {
            Integer moved = cursors.get(element.id);
            if (moved != null) return moved;
            return element.editsText() ? element.selectionEnd : -1;
        }

        /**
         * Moves the reader's cursor one character, word, line or paragraph
         * through the text of a control, the way Compose's traverseAtGranularity
         * does: a field moves its caret, any other text remembers the place.
         * TalkBack speaks the stretch crossed from the traversed event. Answers
         * false at the end of the text, so TalkBack moves on to the next control.
         */
        private boolean traverse(CranposeAccessibilityElement element, Bundle arguments, int action) {
            String text = element.traversableText();
            if (text.isEmpty() || arguments == null) return false;
            int granularity = arguments.getInt(
                    AccessibilityNodeInfo.ACTION_ARGUMENT_MOVEMENT_GRANULARITY_INT, 0);
            boolean extend = arguments.getBoolean(
                    AccessibilityNodeInfo.ACTION_ARGUMENT_EXTEND_SELECTION_BOOLEAN, false);
            boolean forward = action == AccessibilityNodeInfo.ACTION_NEXT_AT_MOVEMENT_GRANULARITY;
            int cursor = cursorOf(element);
            int[] segment = forward ? segmentAfter(text, granularity, cursor)
                    : segmentBefore(text, granularity, cursor);
            if (segment == null) return false;
            int moved = forward ? segment[1] : segment[0];
            cursors.put(element.id, moved);
            if (element.editsText()) {
                int anchor = extend && element.selectionStart >= 0 ? element.selectionStart : moved;
                nativeOnAccessibilitySetSelection(element.id, anchor, moved);
            }
            AccessibilityEvent event = AccessibilityEvent.obtain(
                    AccessibilityEvent.TYPE_VIEW_TEXT_TRAVERSED_AT_MOVEMENT_GRANULARITY);
            event.setFromIndex(segment[0]);
            event.setToIndex(segment[1]);
            event.setAction(action);
            event.setMovementGranularity(granularity);
            event.getText().add(text);
            send(element.id, event);
            return true;
        }

        /**
         * The stretch of text right after the cursor at a granularity, as its
         * two ends, or null at the end of the text. A cursor below zero is
         * the start.
         */
        static int[] segmentAfter(String text, int granularity, int cursor) {
            int from = Math.max(cursor, 0);
            if (from >= text.length()) return null;
            switch (granularity) {
                case AccessibilityNodeInfo.MOVEMENT_GRANULARITY_WORD: {
                    int start = isWordChar(text, from) ? from : wordStartAtOrAfter(text, from);
                    if (start < 0) return null;
                    return new int[] {start, wordEndAfter(text, start)};
                }
                case AccessibilityNodeInfo.MOVEMENT_GRANULARITY_LINE:
                case AccessibilityNodeInfo.MOVEMENT_GRANULARITY_PARAGRAPH: {
                    int end = text.indexOf('\n', from);
                    return new int[] {from, end < 0 ? text.length() : end + 1};
                }
                default: {
                    BreakIterator characters = BreakIterator.getCharacterInstance();
                    characters.setText(text);
                    int end = characters.following(from);
                    return end == BreakIterator.DONE ? null : new int[] {from, end};
                }
            }
        }

        /**
         * The stretch of text right before the cursor at a granularity, as
         * its two ends, or null at the start of the text. A cursor below zero
         * is the end.
         */
        static int[] segmentBefore(String text, int granularity, int cursor) {
            int to = cursor < 0 ? text.length() : Math.min(cursor, text.length());
            if (to <= 0) return null;
            switch (granularity) {
                case AccessibilityNodeInfo.MOVEMENT_GRANULARITY_WORD: {
                    int end = isWordChar(text, to - 1) ? to : wordEndAtOrBefore(text, to);
                    if (end < 0) return null;
                    return new int[] {wordStartBefore(text, end), end};
                }
                case AccessibilityNodeInfo.MOVEMENT_GRANULARITY_LINE:
                case AccessibilityNodeInfo.MOVEMENT_GRANULARITY_PARAGRAPH: {
                    int start = to >= 2 ? text.lastIndexOf('\n', to - 2) + 1 : 0;
                    return new int[] {start, to};
                }
                default: {
                    BreakIterator characters = BreakIterator.getCharacterInstance();
                    characters.setText(text);
                    int start = characters.preceding(to);
                    return start == BreakIterator.DONE ? null : new int[] {start, to};
                }
            }
        }

        /** A word is a run of letters and digits, as it is in Compose's word iterator. */
        private static boolean isWordChar(String text, int index) {
            return index >= 0 && index < text.length()
                    && Character.isLetterOrDigit(text.codePointAt(index));
        }

        private static int wordStartAtOrAfter(String text, int from) {
            for (int index = from; index < text.length(); index++) {
                if (isWordChar(text, index) && !isWordChar(text, index - 1)) return index;
            }
            return -1;
        }

        private static int wordEndAfter(String text, int start) {
            int index = start;
            while (isWordChar(text, index)) index++;
            return index;
        }

        private static int wordEndAtOrBefore(String text, int to) {
            for (int index = to; index > 0; index--) {
                if (isWordChar(text, index - 1) && !isWordChar(text, index)) return index;
            }
            return -1;
        }

        private static int wordStartBefore(String text, int end) {
            int index = end;
            while (isWordChar(text, index - 1)) index--;
            return index;
        }

        private CranposeAccessibilityElement find(int id) {
            return byId.get(id);
        }

        /** Indexes {@link #elements} by id and each container's children by its id. */
        private void indexElements() {
            byId.clear();
            childCounts.clear();
            for (CranposeAccessibilityElement element : elements) {
                byId.put(element.id, element);
                if (element.scrollParent >= 0) {
                    childCounts.put(element.scrollParent, childCounts.get(element.scrollParent) + 1);
                }
            }
            // A container keeps its array of child ids while it keeps as
            // many children.
            for (int index = childIds.size() - 1; index >= 0; index--) {
                if (childIds.valueAt(index).length != childCounts.get(childIds.keyAt(index), -1)) {
                    childIds.removeAt(index);
                }
            }
            for (int index = 0; index < childCounts.size(); index++) {
                int container = childCounts.keyAt(index);
                if (childIds.get(container) == null) {
                    childIds.put(container, new int[childCounts.valueAt(index)]);
                }
                childCounts.setValueAt(index, 0);
            }
            for (CranposeAccessibilityElement element : elements) {
                if (element.scrollParent < 0) continue;
                int at = childCounts.get(element.scrollParent);
                childIds.get(element.scrollParent)[at] = element.id;
                childCounts.put(element.scrollParent, at + 1);
            }
        }

        private void sendEvent(int id, int type) {
            send(id, AccessibilityEvent.obtain(type));
        }

        /**
         * Sends `event` from the control `id`, or from the host itself for
         * {@link #HOST_ID}: a service keys the host's own node by the view,
         * not by a virtual id.
         */
        private void send(int id, AccessibilityEvent event) {
            // A service that just stopped can still have the view root move
            // its accessibility focus, and sending then throws.
            AccessibilityManager manager = (AccessibilityManager)
                    host.getContext().getSystemService(Context.ACCESSIBILITY_SERVICE);
            if (!host.isShown() || !manager.isEnabled()) return;
            event.setPackageName(host.getContext().getPackageName());
            if (id == HOST_ID) {
                event.setSource(host);
            } else {
                event.setSource(host, id);
            }
            sending = true;
            try {
                host.getParent().requestSendAccessibilityEvent(host, event);
            } finally {
                sending = false;
            }
        }
    }

    /** Number of files to accumulate before flushing a streaming batch. */
    private static final int FOLDER_BATCH_SIZE = 32;

    /** How many times to try listing a folder before skipping it (slow cloud /
     * WebDAV shares fail transiently). */
    private static final int FOLDER_QUERY_ATTEMPTS = 4;

    /** Base backoff between folder-listing retries, in ms (grows per attempt). */
    private static final int FOLDER_QUERY_RETRY_MS = 250;

    /** How many times to re-query a folder whose cursor reports
     * {@link DocumentsContract#EXTRA_LOADING} before reporting that the provider
     * could not finish its listing. */
    private static final int FOLDER_LOADING_ATTEMPTS = 24;

    /** Delay between {@link DocumentsContract#EXTRA_LOADING} re-queries, in ms
     * ({@link #FOLDER_LOADING_ATTEMPTS} × this ≈ the time budget for one folder
     * to finish loading). */
    private static final int FOLDER_LOADING_POLL_MS = 250;

    /** Records a granted selection in the native, process-static "resume inbox"
     * so a pick whose result arrives after the requesting activity (and the
     * native app) was destroyed is not lost. Android destroys and recreates the
     * activity when the SAF picker covers it on some devices, tearing down the
     * composition that was awaiting the result; the app drains this inbox on its
     * next start to recover the selection. {@code flags} are the request flags
     * ({@link #FLAG_FOLDER}/{@link #FLAG_MULTIPLE}/{@link #FLAG_WRITABLE}).
     * Implemented in the cdylib. */
    private static native void nativeRecordResumablePick(int flags, String entries);

    /** Implemented in the Rust cdylib. {@code entries} is newline-separated
     * {@code uri\tname\tmime\tsize\tmodified} rows — one per chosen document. */
    private static native void nativeOnFilePicked(
            long token, String entries, boolean cancelled, String error);

    /** A folder was granted (or cancelled/failed). {@code uri} is the tree URI. */
    private static native void nativeOnFolderPicked(
            long token, String uri, boolean cancelled, String error);

    /** A save destination was created (or cancelled/failed). {@code uri} is the
     * new document's URI, which the caller streams into. */
    private static native void nativeOnDocumentCreated(
            long token, String uri, boolean cancelled, String error);

    /** A streaming batch of discovered files ({@code uri\tname} rows). Returns
     * {@code false} once the consumer has gone away, so enumeration can stop. */
    private static native boolean nativeOnFolderEntries(long token, String entries);

    /** Folder enumeration finished, with an optional error. */
    private static native void nativeOnFolderFinished(long token, String error);

    /** A writable folder was picked (or cancelled/failed). {@code uri} is the
     * persisted SAF tree URI on success. */
    private static native void nativeOnWritableFolderPicked(
            long token, String uri, boolean cancelled, String error);

    /** Opens the document picker for a single file. {@code mimeTypes} is a
     * newline-separated filter list, empty for any type. Called from Rust over
     * JNI. */
    public void cranposePickFile(long token, String mimeTypes) {
        pendingToken = token;
        launch(openDocumentIntent(mimeTypes), token, 0);
    }

    /** Opens the document picker for several files at once. Called from Rust
     * over JNI. */
    public void cranposePickFiles(long token, String mimeTypes) {
        pendingToken = token;
        Intent intent = openDocumentIntent(mimeTypes);
        intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        launch(intent, token, FLAG_MULTIPLE);
    }

    private Intent openDocumentIntent(String mimeTypes) {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        String[] types = splitRows(mimeTypes);
        if (types.length == 1) {
            intent.setType(types[0]);
        } else if (types.length > 1) {
            intent.setType("*/*");
            intent.putExtra(Intent.EXTRA_MIME_TYPES, types);
        } else {
            intent.setType("*/*");
        }
        return intent;
    }

    private static String[] splitRows(String rows) {
        if (rows == null || rows.isEmpty()) {
            return new String[0];
        }
        return rows.split("\n");
    }

    /** Opens the document tree picker for a folder. The granted tree URI comes
     * back through {@link #nativeOnFolderPicked}; enumeration is a separate
     * request. Called from Rust over JNI. */
    public void cranposePickFolder(long token) {
        pendingToken = token;
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        launch(intent, token, FLAG_FOLDER);
    }

    /** Streams every file under an already-granted tree URI. Called from Rust
     * over JNI once the application collects the folder's files. */
    public void cranposeStreamFolder(long token, String uriString) {
        final Uri uri = Uri.parse(uriString);
        new Thread(() -> {
            String error = null;
            try {
                streamTree(uri, token);
            } catch (Exception failure) {
                error = failure.toString();
            }
            nativeOnFolderFinished(token, error);
        }, "cranpose-folder-stream").start();
    }

    /** Lists the immediate children of a granted tree (or of one of its
     * sub-documents) as {@code uri\tname\tmime\tsize\tmodified} rows.
     * Directories carry the {@code vnd.android.document/directory} MIME type so
     * the caller can tell them apart. Returns {@code null} on a read failure.
     * Called from Rust over JNI. */
    public String cranposeFolderChildren(String treeUriString, String documentId) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String docId = documentId == null || documentId.isEmpty()
                    ? DocumentsContract.getTreeDocumentId(tree)
                    : documentId;
            Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(tree, docId);
            Cursor cursor = queryChildrenWithRetry(childrenUri);
            if (cursor == null) {
                return null;
            }
            StringBuilder out = new StringBuilder();
            try {
                while (cursor.moveToNext()) {
                    Uri childUri =
                            DocumentsContract.buildDocumentUriUsingTree(tree, cursor.getString(0));
                    appendDocumentRow(out, childUri, cursor);
                }
            } finally {
                cursor.close();
            }
            return out.toString();
        } catch (Exception error) {
            return null;
        }
    }

    /** Opens the document tree picker for a <em>writable</em> folder, taking a
     * persistent read/write grant. The chosen tree URI is reported back through
     * {@link #nativeOnWritableFolderPicked}. Called from Rust over JNI. */
    @SuppressWarnings("deprecation")
    public void cranposePickWritableFolder(long token) {
        pendingToken = token;
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                | Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
        try {
            startActivityForResult(intent, REQUEST_BASE | FLAG_WRITABLE);
        } catch (Exception error) {
            nativeOnWritableFolderPicked(token, null, false, error.toString());
        }
    }

    /**
     * Opens a picked {@code content://} document for reading and returns a
     * detached file descriptor. The Rust caller owns and closes it. Called over
     * JNI when a track is played, so nothing is copied up front.
     */
    public int cranposeOpenUri(String uriString) throws IOException {
        ParcelFileDescriptor descriptor =
                getContentResolver().openFileDescriptor(Uri.parse(uriString), "r");
        if (descriptor == null) {
            throw new IOException("no descriptor for " + uriString);
        }
        return descriptor.detachFd();
    }

    /**
     * How many bytes the document at {@code uriString} is, or {@code -1} where
     * the provider does not say.
     *
     * <p>The provider's own answer, not the descriptor's: a provider that
     * fetches its bytes over a network hands back a pipe, which cannot be
     * stat-ed, while still listing a size for the document. A decoder that
     * knows the length can seek by it instead of reading to the end to find out
     * where the end is.
     */
    public long cranposeContentLength(String uriString) {
        try (Cursor cursor = getContentResolver().query(
                Uri.parse(uriString),
                new String[] {OpenableColumns.SIZE},
                null,
                null,
                null)) {
            if (cursor == null || !cursor.moveToFirst()) {
                return -1;
            }
            int column = cursor.getColumnIndex(OpenableColumns.SIZE);
            if (column < 0 || cursor.isNull(column)) {
                return -1;
            }
            long size = cursor.getLong(column);
            return size > 0 ? size : -1;
        } catch (Exception error) {
            return -1;
        }
    }

    /** The provider's descriptors of the documents being written, by the
     * number of the copy that each Rust writer holds. */
    private final java.util.concurrent.ConcurrentHashMap<Integer, ParcelFileDescriptor> cranposeWrites =
            new java.util.concurrent.ConcurrentHashMap<>();

    /**
     * Opens a {@code content://} document for writing, truncating it first, and
     * returns a copy of its file descriptor that the Rust caller owns and
     * closes. Used to stream a saved document instead of buffering it.
     *
     * <p>The provider's own descriptor stays here until
     * {@link #cranposeFinishUriWrite} closes it. A provider such as the media
     * store records the document's size when that descriptor closes; a detached
     * descriptor never closes, and the document kept the size of its first
     * bytes, or none.
     */
    public int cranposeOpenUriWrite(String uriString) throws IOException {
        ParcelFileDescriptor descriptor =
                getContentResolver().openFileDescriptor(Uri.parse(uriString), "rwt");
        if (descriptor == null) {
            throw new IOException("no writable descriptor for " + uriString);
        }
        int fd = descriptor.dup().detachFd();
        cranposeWrites.put(fd, descriptor);
        return fd;
    }

    /**
     * Closes the provider's descriptor of the write whose copy is {@code fd},
     * before the Rust caller closes that copy. With {@code error} null the
     * document is complete; otherwise the provider hears why it is not.
     */
    public void cranposeFinishUriWrite(int fd, String error) {
        ParcelFileDescriptor descriptor = cranposeWrites.remove(fd);
        if (descriptor == null) {
            return;
        }
        try {
            if (error == null) {
                descriptor.close();
            } else {
                descriptor.closeWithError(error);
            }
        } catch (IOException failure) {
            android.util.Log.w("cranpose", "a written document did not close", failure);
        }
    }

    /** Metadata for one document as {@code name\tmime\tsize\tmodified}, or
     * {@code null} when the provider cannot describe it. */
    public String cranposeDocumentInfo(String uriString) {
        Uri uri = Uri.parse(uriString);
        String[] columns = {
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
                DocumentsContract.Document.COLUMN_SIZE,
                DocumentsContract.Document.COLUMN_LAST_MODIFIED,
        };
        try (Cursor cursor = getContentResolver().query(uri, columns, null, null, null)) {
            if (cursor == null || !cursor.moveToFirst()) {
                return null;
            }
            return sanitize(cursor.isNull(0) ? "" : cursor.getString(0))
                    + '\t' + (cursor.isNull(1) ? "" : cursor.getString(1))
                    + '\t' + (cursor.isNull(2) ? "" : Long.toString(cursor.getLong(2)))
                    + '\t' + (cursor.isNull(3) ? "" : Long.toString(cursor.getLong(3)));
        } catch (Exception error) {
            return null;
        }
    }

    /** Writes (overwriting) {@code contents} to a file named {@code name} in the
     * writable tree. Returns 0 on success, 1 on permission failure (read-only),
     * 2 on any other error. Called from the Rust sync worker thread over JNI. */
    public int cranposeFolderWrite(String treeUriString, String name, byte[] contents) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            Uri parent = DocumentsContract.buildDocumentUriUsingTree(tree, treeDocId);
            String docId = findWritableChildId(tree, treeDocId, name);
            Uri docUri;
            if (docId != null) {
                docUri = DocumentsContract.buildDocumentUriUsingTree(tree, docId);
            } else {
                docUri = createDocumentWithRetry(parent, name);
                if (docUri == null) {
                    return 2;
                }
            }
            try (OutputStream output = getContentResolver().openOutputStream(docUri, "wt")) {
                if (output == null) {
                    return 2;
                }
                output.write(contents);
            }
            return 0;
        } catch (SecurityException error) {
            return 1;
        } catch (Exception error) {
            return 2;
        }
    }

    /** Lists immediate child files (directories excluded) as
     * {@code name\tsize\tmodified} rows, newline-joined. Returns {@code null}
     * only on a hard read failure (an empty folder is ""). */
    public String cranposeFolderList(String treeUriString) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(tree, treeDocId);
            Cursor cursor = queryChildrenWithRetry(childrenUri);
            if (cursor == null) {
                return null;
            }
            StringBuilder out = new StringBuilder();
            try {
                while (cursor.moveToNext()) {
                    String name = cursor.getString(1);
                    String mime = cursor.getString(2);
                    if (name == null || DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                        continue;
                    }
                    if (out.length() > 0) {
                        out.append('\n');
                    }
                    out.append(sanitize(name))
                            .append('\t').append(cursor.isNull(3) ? "" : Long.toString(cursor.getLong(3)))
                            .append('\t').append(cursor.isNull(4) ? "" : Long.toString(cursor.getLong(4)));
                }
            } finally {
                cursor.close();
            }
            return out.toString();
        } catch (Exception error) {
            return null;
        }
    }

    /** Opens a child of the writable tree for reading and returns a detached
     * descriptor, or -1 when the file is absent or unreadable. Called from the
     * Rust worker thread over JNI so a large file streams instead of being
     * buffered. */
    public int cranposeFolderOpenRead(String treeUriString, String name) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String docId = findWritableChildId(tree, DocumentsContract.getTreeDocumentId(tree), name);
            if (docId == null) {
                return -1;
            }
            Uri docUri = DocumentsContract.buildDocumentUriUsingTree(tree, docId);
            ParcelFileDescriptor descriptor =
                    getContentResolver().openFileDescriptor(docUri, "r");
            return descriptor == null ? -1 : descriptor.detachFd();
        } catch (Exception error) {
            return -1;
        }
    }

    /** Creates (or truncates) a child of the writable tree and returns a
     * detached write descriptor, or -1 on failure. Callers stage under a
     * temporary name and commit with {@link #cranposeFolderCommit}. */
    public int cranposeFolderOpenWrite(String treeUriString, String name) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            Uri parent = DocumentsContract.buildDocumentUriUsingTree(tree, treeDocId);
            String docId = findWritableChildId(tree, treeDocId, name);
            Uri docUri = docId != null
                    ? DocumentsContract.buildDocumentUriUsingTree(tree, docId)
                    : createDocumentWithRetry(parent, name);
            if (docUri == null) {
                return -1;
            }
            ParcelFileDescriptor descriptor =
                    getContentResolver().openFileDescriptor(docUri, "rwt");
            return descriptor == null ? -1 : descriptor.detachFd();
        } catch (Exception error) {
            return -1;
        }
    }

    /** Replaces {@code finalName} with the staged {@code stagingName}. Returns 0
     * on success, 1 when the tree is read-only, 2 otherwise. */
    public int cranposeFolderCommit(String treeUriString, String stagingName, String finalName) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            String stagingId = findWritableChildId(tree, treeDocId, stagingName);
            if (stagingId == null) {
                return 2;
            }
            String existingId = findWritableChildId(tree, treeDocId, finalName);
            if (existingId != null) {
                DocumentsContract.deleteDocument(getContentResolver(),
                        DocumentsContract.buildDocumentUriUsingTree(tree, existingId));
            }
            Uri staged = DocumentsContract.buildDocumentUriUsingTree(tree, stagingId);
            return DocumentsContract.renameDocument(getContentResolver(), staged, finalName) == null
                    ? 2
                    : 0;
        } catch (SecurityException error) {
            return 1;
        } catch (Exception error) {
            return 2;
        }
    }

    /** Reads the file {@code name} as bytes, or {@code null} if absent/unreadable. */
    public byte[] cranposeFolderRead(String treeUriString, String name) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            String docId = findWritableChildId(tree, treeDocId, name);
            if (docId == null) {
                return null;
            }
            Uri docUri = DocumentsContract.buildDocumentUriUsingTree(tree, docId);
            try (InputStream input = getContentResolver().openInputStream(docUri)) {
                if (input == null) {
                    return null;
                }
                ByteArrayOutputStream buffer = new ByteArrayOutputStream();
                byte[] chunk = new byte[8192];
                int read;
                while ((read = input.read(chunk)) >= 0) {
                    buffer.write(chunk, 0, read);
                }
                return buffer.toByteArray();
            }
        } catch (Exception error) {
            return null;
        }
    }

    /** Deletes the file {@code name}. Returns 0 on success (or already gone), 2 otherwise. */
    public int cranposeFolderRemove(String treeUriString, String name) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            String docId = findWritableChildId(tree, treeDocId, name);
            if (docId == null) {
                return 0;
            }
            Uri docUri = DocumentsContract.buildDocumentUriUsingTree(tree, docId);
            return DocumentsContract.deleteDocument(getContentResolver(), docUri) ? 0 : 2;
        } catch (Exception error) {
            return 2;
        }
    }

    /** Whether the tree is writable now: a persisted write grant exists AND a
     * probe document can be created and deleted (catching a read-only backing
     * store such as a read-only WebDAV mount). */
    public boolean cranposeFolderWritable(String treeUriString) {
        try {
            Uri tree = Uri.parse(treeUriString);
            String treeDocId = DocumentsContract.getTreeDocumentId(tree);
            Uri parent = DocumentsContract.buildDocumentUriUsingTree(tree, treeDocId);
            // Ground truth: actually create (then delete) a probe document. We do
            // NOT pre-gate on UriPermission.isWritePermission(): some third-party
            // document providers (rclone / WebDAV via RoundSync) grant working
            // write access while the persisted permission reads back WITHOUT the
            // write flag, which produced false "read-only" results on folders the
            // user can demonstrably write to. createDocumentWithRetry rides out a
            // cold/slow network provider; a genuinely read-only folder throws
            // SecurityException and returns null promptly.
            String existing = findWritableChildId(tree, treeDocId, WRITABLE_PROBE_NAME);
            if (existing != null) {
                DocumentsContract.deleteDocument(
                        getContentResolver(),
                        DocumentsContract.buildDocumentUriUsingTree(tree, existing));
            }
            Uri probe = createDocumentWithRetry(parent, WRITABLE_PROBE_NAME);
            if (probe == null) {
                return false;
            }
            DocumentsContract.deleteDocument(getContentResolver(), probe);
            return true;
        } catch (Exception error) {
            return false;
        }
    }

    /** Whether the app still holds the persisted grant on the tree. Only the
     * read flag counts: rclone through RoundSync writes to trees whose grant
     * reads back without the write flag. Called from the Rust worker thread
     * after a folder call fails, to tell a lost grant from other failures. */
    public boolean cranposeFolderAccessible(String treeUriString) {
        Uri tree = Uri.parse(treeUriString);
        for (UriPermission permission : getContentResolver().getPersistedUriPermissions()) {
            if (permission.isReadPermission() && tree.equals(permission.getUri())) {
                return true;
            }
        }
        return false;
    }

    /** Creates a document, retrying a slow/flaky network provider (a WebDAV /
     * cloud share mounted through RoundSync can transiently return {@code null}
     * or throw before it settles, just like a folder listing). Returns the new
     * document URI, or {@code null} if it never succeeded. A
     * {@link SecurityException} means the tree is genuinely read-only, so we stop
     * immediately rather than retry. */
    private Uri createDocumentWithRetry(Uri parent, String name) {
        for (int attempt = 1; ; attempt++) {
            try {
                Uri doc = DocumentsContract.createDocument(
                        getContentResolver(), parent, "application/octet-stream", name);
                if (doc != null) {
                    return doc;
                }
            } catch (SecurityException readOnly) {
                return null;
            } catch (Exception transientError) {
                // Slow/flaky provider — fall through and retry.
            }
            if (attempt >= FOLDER_QUERY_ATTEMPTS
                    || !sleepQuietly((long) FOLDER_QUERY_RETRY_MS * attempt)) {
                return null;
            }
        }
    }

    /** Finds the document id of a direct child by display name, or {@code null}. */
    private String findWritableChildId(Uri treeUri, String treeDocId, String name) {
        Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, treeDocId);
        Cursor cursor = queryChildrenWithRetry(childrenUri);
        if (cursor == null) {
            return null;
        }
        try {
            while (cursor.moveToNext()) {
                if (name.equals(cursor.getString(1))) {
                    return cursor.getString(0);
                }
            }
        } finally {
            cursor.close();
        }
        return null;
    }

    @SuppressWarnings("deprecation")
    private void launch(Intent intent, long token, int flags) {
        try {
            startActivityForResult(intent, REQUEST_BASE | flags);
        } catch (Exception error) {
            if ((flags & FLAG_FOLDER) != 0) {
                nativeOnFolderPicked(token, null, false, error.toString());
            } else if ((flags & FLAG_SAVE) != 0) {
                nativeOnDocumentCreated(token, null, false, error.toString());
            } else {
                nativeOnFilePicked(token, null, false, error.toString());
            }
        }
    }

    @Override
    @SuppressWarnings("deprecation")
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        ServiceActivityResultHandler handler = SERVICE_ACTIVITY_RESULTS.get(requestCode);
        if (handler != null) {
            handler.onActivityResult(this, resultCode, data);
            return;
        }
        if ((requestCode & 0xFFFF0000) != REQUEST_BASE) {
            return;
        }
        final long token = pendingToken;
        final int flags = requestCode & 0x0000FFFF;
        final boolean ok = resultCode == RESULT_OK && data != null;
        final Uri primary = ok ? data.getData() : null;

        if ((flags & FLAG_SAVE) != 0) {
            if (primary == null) {
                nativeOnDocumentCreated(token, null, true, null);
            } else {
                nativeOnDocumentCreated(token, primary.toString(), false, null);
            }
            return;
        }

        if ((flags & FLAG_WRITABLE) != 0) {
            if (primary == null) {
                nativeOnWritableFolderPicked(token, null, true, null);
                return;
            }
            try {
                getContentResolver().takePersistableUriPermission(primary,
                        Intent.FLAG_GRANT_READ_URI_PERMISSION
                                | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
                // Record the grant in the resume inbox before delivering it, so a
                // pick whose activity was recreated mid-prompt (tearing down the
                // awaiting composition) can still be reclaimed on the next start.
                // Live delivery below clears the inbox on the happy path.
                nativeRecordResumablePick(flags, primary.toString());
                nativeOnWritableFolderPicked(token, primary.toString(), false, null);
            } catch (Exception error) {
                nativeOnWritableFolderPicked(token, null, false, error.toString());
            }
            return;
        }

        if ((flags & FLAG_FOLDER) != 0) {
            if (primary == null) {
                nativeOnFolderPicked(token, null, true, null);
                return;
            }
            try {
                getContentResolver().takePersistableUriPermission(
                        primary, Intent.FLAG_GRANT_READ_URI_PERMISSION);
            } catch (SecurityException ignored) {
            }
            // Record the grant *before* delivering it, so that if this activity
            // was recreated (the SAF picker covered and destroyed it, tearing down
            // the awaiting composition) the next app start can still reclaim it.
            // Live delivery clears the inbox on the happy path.
            nativeRecordResumablePick(flags, primary.toString());
            nativeOnFolderPicked(token, primary.toString(), false, null);
            return;
        }

        final List<Uri> documents = pickedDocuments(data, primary);
        if (documents.isEmpty()) {
            nativeOnFilePicked(token, null, true, null);
            return;
        }
        // Describing documents only reads provider metadata, but a slow provider
        // can still take a moment, so never do it on the UI thread.
        new Thread(() -> {
            try {
                String entries = describeDocuments(documents);
                // A single- or multi-file pick can also be lost to an activity
                // recreation, so record it for resume before delivering.
                nativeRecordResumablePick(flags, entries);
                nativeOnFilePicked(token, entries, false, null);
            } catch (Exception error) {
                nativeOnFilePicked(token, null, false, error.toString());
            }
        }, "cranpose-file-picker").start();
    }

    /** Every document the user chose: the {@code ClipData} items of a
     * multi-selection, or the single {@code getData()} URI. */
    private static List<Uri> pickedDocuments(Intent data, Uri primary) {
        List<Uri> documents = new ArrayList<>();
        ClipData clip = data == null ? null : data.getClipData();
        if (clip != null) {
            for (int index = 0; index < clip.getItemCount(); index++) {
                Uri uri = clip.getItemAt(index).getUri();
                if (uri != null) {
                    documents.add(uri);
                }
            }
        }
        if (documents.isEmpty() && primary != null) {
            documents.add(primary);
        }
        return documents;
    }

    private String describeDocuments(List<Uri> documents) {
        StringBuilder out = new StringBuilder();
        for (Uri uri : documents) {
            try {
                getContentResolver().takePersistableUriPermission(
                        uri, Intent.FLAG_GRANT_READ_URI_PERMISSION);
            } catch (SecurityException ignored) {
                // Some providers only grant access for the current session.
            }
            if (out.length() > 0) {
                out.append('\n');
            }
            String info = cranposeDocumentInfo(uri.toString());
            out.append(uri.toString()).append('\t')
                    .append(info == null
                            ? sanitize(displayName(uri, "file")) + "\t\t\t"
                            : info);
        }
        return out.toString();
    }

    private String describeFile(Uri uri) {
        return uri.toString() + "\t" + sanitize(displayName(uri, "file"));
    }

    /** Walks {@code treeUri} depth-first, flushing files to Rust in batches as
     * they are found. Stops early if the consumer drops the stream. */
    private void streamTree(Uri treeUri, long token) {
        try {
            getContentResolver().takePersistableUriPermission(
                    treeUri, Intent.FLAG_GRANT_READ_URI_PERMISSION);
        } catch (SecurityException ignored) {
        }
        Batch batch = new Batch(token);
        collectTreeStreaming(treeUri, DocumentsContract.getTreeDocumentId(treeUri), batch);
        batch.flush();
    }

    /** Returns {@code false} once the consumer has gone away, so recursion can
     * unwind without finishing the walk. */
    private boolean collectTreeStreaming(Uri treeUri, String documentId, Batch batch) {
        if (batch.stopped()) {
            return false;
        }
        Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, documentId);
        // Provider failures must reach the collector; an unreadable listing
        // does not mean that the folder is empty.
        Cursor cursor = queryChildrenWithRetry(childrenUri);
        if (cursor == null) {
            return !batch.stopped();
        }
        try {
            while (cursor.moveToNext()) {
                if (batch.stopped()) {
                    return false;
                }
                String childId = cursor.getString(0);
                String mime = cursor.getString(2);
                if (DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                    if (!collectTreeStreaming(treeUri, childId, batch)) {
                        return false;
                    }
                } else {
                    Uri childUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, childId);
                    batch.add(childUri, cursor);
                }
            }
        } finally {
            cursor.close();
        }
        return !batch.stopped();
    }

    /** Lists a folder's children, retrying transient provider failures (a slow
     * cloud/WebDAV share throws intermittently). A persistent failure is
     * reported to the collector. Interruption returns {@code null}. */
    private Cursor queryChildrenWithRetry(Uri childrenUri) {
        String[] columns = {
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
                DocumentsContract.Document.COLUMN_SIZE,
                DocumentsContract.Document.COLUMN_LAST_MODIFIED,
        };
        int errorAttempt = 0;
        int loadingAttempt = 0;
        while (true) {
            Cursor cursor;
            try {
                cursor = getContentResolver().query(childrenUri, columns, null, null, null);
                if (cursor == null) {
                    throw new IllegalStateException("Document provider returned no folder cursor");
                }
            } catch (Exception error) {
                errorAttempt++;
                if (errorAttempt >= FOLDER_QUERY_ATTEMPTS) {
                    throw new IllegalStateException(
                            "Cannot read folder after " + errorAttempt + " attempts: " + childrenUri, error);
                }
                if (!sleepQuietly((long) FOLDER_QUERY_RETRY_MS * errorAttempt)) {
                    return null;
                }
                continue;
            }
            // A slow network document provider (RoundSync/rclone, a mounted WebDAV
            // share) returns an EMPTY cursor immediately with EXTRA_LOADING=true
            // while it fetches the real listing over the wire, then notifies and
            // serves the cached result on the next query. Reading the cursor right
            // now yields zero children, so the folder — even the picked root — looks
            // empty ("adds nothing"). Re-query until it stops loading (or we run out
            // of patience) instead of trusting the placeholder.
            if (isLoading(cursor)) {
                cursor.close();
                if (loadingAttempt >= FOLDER_LOADING_ATTEMPTS) {
                    throw new IllegalStateException("Document provider is still loading the folder: " + childrenUri);
                }
                loadingAttempt++;
                if (!sleepQuietly(FOLDER_LOADING_POLL_MS)) {
                    return null;
                }
                continue;
            }
            return cursor;
        }
    }

    /** True if the provider flagged this cursor as still fetching its results. */
    private static boolean isLoading(Cursor cursor) {
        Bundle extras = cursor.getExtras();
        return extras != null && extras.getBoolean(DocumentsContract.EXTRA_LOADING, false);
    }

    /** Sleeps, returning {@code false} (so callers can bail) if interrupted. */
    private static boolean sleepQuietly(long millis) {
        try {
            Thread.sleep(millis);
            return true;
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
            return false;
        }
    }

    /** Accumulates {@code uri\tname} rows and flushes them to Rust every
     * {@link #FOLDER_BATCH_SIZE} files, recording when the consumer stops. */
    private final class Batch {
        private final long token;
        private final StringBuilder rows = new StringBuilder();
        private int count;
        private boolean stopped;

        Batch(long token) {
            this.token = token;
        }

        void add(Uri uri, Cursor cursor) {
            if (stopped) {
                return;
            }
            appendDocumentRow(rows, uri, cursor);
            count++;
            if (count >= FOLDER_BATCH_SIZE) {
                flush();
            }
        }

        void flush() {
            if (stopped || rows.length() == 0) {
                return;
            }
            boolean keepGoing = nativeOnFolderEntries(token, rows.toString());
            rows.setLength(0);
            count = 0;
            if (!keepGoing) {
                stopped = true;
            }
        }

        boolean stopped() {
            return stopped;
        }
    }

    /** Appends one {@code uri\tname\tmime\tsize\tmodified} row read from a
     * children cursor positioned on the document. The projection is the one
     * {@link #queryChildrenWithRetry} requests. */
    private void appendDocumentRow(StringBuilder out, Uri uri, Cursor cursor) {
        if (out.length() > 0) {
            out.append('\n');
        }
        out.append(uri.toString())
                .append('\t').append(sanitize(cursor.isNull(1) ? "" : cursor.getString(1)))
                .append('\t').append(cursor.isNull(2) ? "" : cursor.getString(2))
                .append('\t').append(cursor.isNull(3) ? "" : Long.toString(cursor.getLong(3)))
                .append('\t').append(cursor.isNull(4) ? "" : Long.toString(cursor.getLong(4)));
    }

    private String displayName(Uri uri, String fallback) {
        try (Cursor cursor = getContentResolver().query(uri, null, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                int column = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (column >= 0) {
                    String name = cursor.getString(column);
                    if (name != null && !name.isEmpty()) {
                        return name;
                    }
                }
            }
        } catch (Exception ignored) {
        }
        return fallback;
    }

    /** The transport joins rows with newlines and fields with tabs, so strip
     * those from display names. */
    private String sanitize(String name) {
        if (name == null) {
            return "";
        }
        return name.replace('\t', ' ').replace('\n', ' ').replace('\r', ' ');
    }

    // ------------------------------------------------------------------
    // Platform capabilities (share, notifications, clipboard, haptics,
    // network status, window insets, save-file) — the Android backends of
    // cranpose_services. Rust calls the cranpose* methods over JNI; the
    // native* methods push events back into the cdylib.
    // ------------------------------------------------------------------

    private static final int REQ_NOTIFY_PERMISSION = 0x0C9B;

    /** Bytes staged for an in-flight ACTION_CREATE_DOCUMENT save. */
    private ConnectivityManager.NetworkCallback cranposeNetworkCallback;

    /** Current network state (online, metered) changed; metered is ignored offline. */
    private static native void nativeOnNetworkStatus(boolean online, boolean metered);
    private static native void nativeOnNetworkRegistration(boolean registered);

    /** System-bar/cutout insets changed (physical px). */
    private static native void nativeOnInsetsChanged(int left, int top, int right, int bottom);

    /** The border of the window's surface around the window's frame (physical px). */
    private static native void nativeOnSurfaceBorder(int left, int top);

    /** The size of the window's frame (physical px), where the system tells no border. */
    private static native void nativeOnSurfaceFrame(int width, int height);

    /** Opens the surface of the window while the native loop composes the first frame. */
    private static native void nativeOpenSurface(Surface surface);

    /**
     * A link the application was opened with: the deep link of a tapped notification, or
     * the URL of a VIEW intent in one of the application's schemes.
     */
    private static native void nativeOnOpenedLink(String link);

    /** A new launching intent replaced the old one; carries re-encoded extras. */
    private static native void nativeOnLaunchArguments(String payload);

    /**
     * Loads the app's native library into this class loader so that the {@code native}
     * methods declared above can resolve.
     *
     * <p>{@link NativeActivity} loads the library itself, but through libnativeloader's
     * {@code OpenNativeLibrary}, which never registers it with ART's JNI method resolver.
     * The native entry point still runs, so the app appears to start, and then the first
     * synchronous Java-to-native call dies with {@code UnsatisfiedLinkError} even though
     * the symbol is present in the packaged {@code .so}. Loading it here, before
     * {@code super.onCreate}, is what makes the symbols resolvable from Java.
     *
     * <p>The library name comes from the same {@code android.app.lib_name} manifest
     * meta-data that {@link NativeActivity} reads, so subclasses need no extra wiring.
     */
    private void loadCranposeNativeLibrary() {
        loadNativeLibrary(this, getComponentName());
    }

    /**
     * Loads the native library {@code activity} names in its manifest
     * meta-data, the one {@link NativeActivity} reads: for this activity, and
     * for a receiver or service that runs native code without it. Returns
     * whether the library is loaded.
     */
    static boolean loadNativeLibrary(
            android.content.Context context, android.content.ComponentName activity) {
        String libraryName = DEFAULT_NATIVE_LIB_NAME;
        try {
            android.content.pm.ActivityInfo info =
                    context.getPackageManager()
                            .getActivityInfo(
                                    activity,
                                    android.content.pm.PackageManager.GET_META_DATA);
            if (info.metaData != null) {
                String declared = info.metaData.getString(NATIVE_LIB_NAME_META_DATA);
                if (declared != null && !declared.isEmpty()) {
                    libraryName = declared;
                }
            }
        } catch (android.content.pm.PackageManager.NameNotFoundException error) {
            android.util.Log.w("cranpose", "activity info unavailable; using default lib name", error);
        }
        try {
            System.loadLibrary(libraryName);
            return true;
        } catch (UnsatisfiedLinkError error) {
            android.util.Log.w("cranpose", "could not load native library " + libraryName, error);
            return false;
        }
    }

    /**
     * Makes the native content view focusable and gives it focus.
     *
     * <p>Wear OS delivers rotary encoder events — the Pixel Watch crown, the Galaxy
     * Watch bezel — only to a focused view. {@link NativeActivity} never marks its
     * content view focusable, so without this the crown produces nothing at all, with
     * no error to explain the silence. Touch is unaffected, which makes it look like
     * the app simply ignores the crown.
     *
     * <p>Re-applied from {@code onWindowFocusChanged} because the window can hand
     * focus elsewhere (dialogs, IME) and not give it back to the content view.
     * A text editor that has focus keeps it there: taking it would close the
     * keyboard whenever a popup over the window closes, an autofill dropdown
     * among them.
     */
    private void focusNativeContentView() {
        View content = findViewById(android.R.id.content);
        if (content instanceof android.view.ViewGroup) {
            android.view.ViewGroup group = (android.view.ViewGroup) content;
            if (group.getChildCount() > 0) {
                content = group.getChildAt(0);
            }
        }
        if (content == null) {
            return;
        }
        content.setFocusable(true);
        content.setFocusableInTouchMode(true);
        content.requestFocus();
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        CranposeProcess.beforeActivity();
        loadCranposeNativeLibrary();
        super.onCreate(savedInstanceState);
        installTrimMemoryHook();
        focusNativeContentView();
        installInsetsListener();
        installDragAndDropListener();
        trackAccessibilityState();
        reportAccessibilityOptions();
        registerNetworkCallback();
        // A recreated activity keeps the intent it was launched with, which the
        // application already took.
        if (savedInstanceState == null) {
            dispatchDeeplink(getIntent());
            dispatchIncomingShares(getIntent());
        }
        registerBackCallback();
    }

    private void registerBackCallback() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            return;
        }
        OnBackInvokedCallback callback =
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE
                        ? new PredictiveBack()
                        : this::onPlatformBack;
        getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback);
    }

    private void onPlatformBack() {
        if (!nativeOnBackInvoked()) {
            finish();
        }
    }

    /** Hands the steps of a predictive back gesture to the app as it moves. */
    @TargetApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private final class PredictiveBack implements OnBackAnimationCallback {
        @Override
        public void onBackStarted(BackEvent event) {
            nativeOnBackGesture(BACK_GESTURE_STARTED, event.getProgress(), event.getSwipeEdge());
        }

        @Override
        public void onBackProgressed(BackEvent event) {
            nativeOnBackGesture(
                    BACK_GESTURE_PROGRESSED, event.getProgress(), event.getSwipeEdge());
        }

        @Override
        public void onBackCancelled() {
            nativeOnBackGesture(BACK_GESTURE_CANCELLED, 0f, 0);
        }

        @Override
        public void onBackInvoked() {
            onPlatformBack();
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        View focused = getCurrentFocus();
        if (hasFocus && (focused == null || !focused.onCheckIsTextEditor())) {
            focusNativeContentView();
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        dispatchDeeplink(intent);
        dispatchIncomingShares(intent);
        // setIntent above is what makes getIntent() — and therefore the encoder —
        // report the new extras, mirroring what a Compose activity sees.
        nativeOnLaunchArguments(cranposeEncodeLaunchArguments());
    }

    // Android may mirror both extras in ClipData. Read each representation once.
    private static void readShareItems(Intent intent, ArrayList<Uri> uris) {
        boolean multiple = Intent.ACTION_SEND_MULTIPLE.equals(intent.getAction());
        ArrayList<CharSequence> texts = new ArrayList<>();
        ArrayList<?> values = multiple
                ? intent.getCharSequenceArrayListExtra(Intent.EXTRA_TEXT) : null;
        if (values != null) {
            for (Object value : values) {
                if (value instanceof CharSequence) {
                    texts.add((CharSequence) value);
                }
            }
        } else {
            CharSequence text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
            if (text != null) {
                texts.add(text);
            }
        }
        ClipData clip = intent.getClipData();
        if (clip != null) {
            boolean readText = texts.isEmpty();
            boolean readUris = uris.isEmpty();
            for (int index = 0; index < clip.getItemCount(); index++) {
                ClipData.Item item = clip.getItemAt(index);
                if (readText && item.getText() != null) {
                    texts.add(item.getText());
                }
                if (readUris && item.getUri() != null) {
                    uris.add(item.getUri());
                }
            }
        }
        for (CharSequence text : texts) {
            if (text.length() != 0) {
                nativeOnIncomingText(text.toString());
            }
        }
    }

    private void dispatchIncomingShares(Intent intent) {
        String action = intent == null ? null : intent.getAction();
        if (!Intent.ACTION_SEND.equals(action) && !Intent.ACTION_SEND_MULTIPLE.equals(action)
                && !Intent.ACTION_VIEW.equals(action)) {
            return;
        }
        ArrayList<Uri> uris = new ArrayList<>();
        if (Intent.ACTION_SEND.equals(action)) {
            Uri uri = incomingStream(intent);
            if (uri != null) {
                uris.add(uri);
            }
        } else if (Intent.ACTION_SEND_MULTIPLE.equals(action)) {
            ArrayList<Uri> shared = incomingStreams(intent);
            if (shared != null) {
                uris.addAll(shared);
            }
        } else if (intent.getData() != null) {
            Uri data = intent.getData();
            String scheme = data.getScheme();
            if (!"content".equalsIgnoreCase(scheme) && !"file".equalsIgnoreCase(scheme)) {
                // A link in one of the application's schemes, not a file to open.
                nativeOnOpenedLink(data.toString());
                return;
            }
            uris.add(data);
        }
        if (!Intent.ACTION_VIEW.equals(action)) {
            readShareItems(intent, uris);
        }
        if (uris.isEmpty()) {
            return;
        }
        String declaredType = intent.getType() == null ? "" : intent.getType();
        // The URI is published, not the bytes: the framework opens it through the
        // content resolver when the application actually reads it, so sharing a
        // multi-gigabyte video costs nothing until it is used.
        new Thread(() -> {
            for (Uri uri : uris) {
                if (uri == null || !"content".equalsIgnoreCase(uri.getScheme())) {
                    continue;
                }
                try {
                    android.content.pm.ProviderInfo provider =
                            getPackageManager().resolveContentProvider(uri.getAuthority(), 0);
                    if (provider != null && getPackageName().equals(provider.packageName)) {
                        continue;
                    }
                    String mimeType = declaredType;
                    if (mimeType.isEmpty() || mimeType.endsWith("/*")) {
                        String resolved = getContentResolver().getType(uri);
                        mimeType = resolved == null ? "" : resolved;
                    }
                    nativeOnIncomingContent(
                            sanitize(displayName(uri, "shared")), mimeType, uri.toString());
                } catch (Exception error) {
                    android.util.Log.w("cranpose", "incoming share failed: "
                            + error.getClass().getSimpleName());
                }
            }
        }, "cranpose-incoming-share").start();
    }

    @Override
    protected void onPause() {
        unregisterCranposeScreenCaptureCallback();
        cranposeWebViews.setVisible(false);
        cranposePaused = true;
        if (cranposeBackgroundActive) {
            askForCranposeBackgroundService();
        }
        if (cranposeCamera != null) {
            cranposeCamera.stop();
        }
        cranposeFirstComposition.awaitLoop(super::onPause);
    }

    @Override
    protected void onResume() {
        if (!cranposeEverResumed) {
            cranposeFirstComposition.expectWindowOf(this);
        }
        super.onResume();
        cranposeWebViews.setVisible(true);
        reportAccessibilityOptions();
        cranposePaused = false;
        cranposeEverResumed = true;
        resumeCranposeCamera();
        registerCranposeScreenCaptureCallback();
        cranposeBackgroundServiceHandler.removeCallbacks(cranposeBackgroundServiceAsk);
        CranposeBackgroundService.stop(this);
    }

    private void registerCranposeScreenCaptureCallback() {
        if (Build.VERSION.SDK_INT < 34 || cranposeScreenCaptureCallback != null) {
            return;
        }
        try {
            Activity.ScreenCaptureCallback callback =
                    () -> nativeOnScreenshotCaptured();
            registerScreenCaptureCallback(getMainExecutor(), callback);
            cranposeScreenCaptureCallback = callback;
        } catch (SecurityException ignored) {
            // App manifest does not declare DETECT_SCREEN_CAPTURE.
        }
    }

    private void unregisterCranposeScreenCaptureCallback() {
        if (Build.VERSION.SDK_INT < 34 || cranposeScreenCaptureCallback == null) {
            return;
        }
        try {
            unregisterScreenCaptureCallback(
                    (Activity.ScreenCaptureCallback) cranposeScreenCaptureCallback);
        } catch (IllegalStateException | SecurityException ignored) {
        }
        cranposeScreenCaptureCallback = null;
    }

    private static final java.util.concurrent.atomic.AtomicBoolean cranposeTrimHookInstalled =
            new java.util.concurrent.atomic.AtomicBoolean();

    // Registered on the application context rather than overriding the
    // activity's onTrimMemory: activity dispatch does not fire on every
    // OEM build (seen absent on an EMUI Android 10 phone), while registered
    // callbacks receive every trim on every version.
    private void installTrimMemoryHook() {
        if (!cranposeTrimHookInstalled.compareAndSet(false, true)) {
            return;
        }
        getApplicationContext().registerComponentCallbacks(new android.content.ComponentCallbacks2() {
            @Override
            public void onTrimMemory(int level) {
                nativeOnTrimMemory(level);
            }

            @Override
            public void onConfigurationChanged(android.content.res.Configuration configuration) {}

            @Override
            @SuppressWarnings("deprecation")
            public void onLowMemory() {
                nativeOnTrimMemory(TRIM_MEMORY_COMPLETE);
            }
        });
    }

    @Override
    public void onRequestPermissionsResult(
            int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode != REQUEST_CAMERA) {
            // A request this activity did not make itself: a service's, such
            // as the heart-rate sensor's. Rust routes each answer to the
            // service that asked, one "permission<TAB>granted" line each.
            // A refusal is remembered: after one, Android stops showing its
            // prompt, and only the services can tell the person so.
            android.content.SharedPreferences.Editor refused =
                    getSharedPreferences(REFUSED_PERMISSIONS, Context.MODE_PRIVATE).edit();
            StringBuilder results = new StringBuilder();
            for (int at = 0; at < permissions.length && at < grantResults.length; at++) {
                if (grantResults[at] != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                    refused.putBoolean(permissions[at], true);
                }
                results.append(permissions[at])
                        .append('\t')
                        .append(grantResults[at] == android.content.pm.PackageManager.PERMISSION_GRANTED
                                ? '1' : '0')
                        .append('\n');
            }
            // An interrupted prompt may return two empty arrays. Notify the
            // waiting microphone control without storing a refusal.
            if (requestCode == REQUEST_MICROPHONE && results.length() == 0) {
                results.append(android.Manifest.permission.RECORD_AUDIO).append("\t0\n");
            }
            refused.apply();
            nativeOnPermissionsResult(results.toString());
            return;
        }
        cranposeCameraPermissionPending = false;
        if (!cranposeCameraRequested) {
            return;
        }
        if (grantResults.length > 0
                && grantResults[0] == android.content.pm.PackageManager.PERMISSION_GRANTED) {
            resumeCranposeCamera();
        } else {
            CranposeCamera.onCameraFailed("Camera permission is denied. Allow Camera in this app's Android settings.");
        }
    }

    @Override
    protected void onDestroy() {
        releaseDropPermissions();
        cranposeWebViews.close();
        cranposeBackgroundServiceHandler.removeCallbacks(cranposeBackgroundServiceAsk);
        CranposeBackgroundService.stop(this);
        if (cranposeAccessibilityStateListener != null) {
            AccessibilityManager manager =
                    (AccessibilityManager) getSystemService(Context.ACCESSIBILITY_SERVICE);
            if (manager != null) {
                manager.removeAccessibilityStateChangeListener(
                        cranposeAccessibilityStateListener);
                manager.removeTouchExplorationStateChangeListener(cranposeScreenReaderListener);
            }
            cranposeAccessibilityStateListener = null;
            cranposeScreenReaderListener = null;
        }
        if (cranposeCamera != null) {
            cranposeCamera.stop();
        }
        if (cranposeMedia != null) {
            cranposeMedia.release();
        }
        if (cranposeNetworkCallback != null) {
            try {
                ConnectivityManager manager =
                        (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
                if (manager != null) {
                    manager.unregisterNetworkCallback(cranposeNetworkCallback);
                }
            } catch (Exception ignored) {
            }
            cranposeNetworkCallback = null;
            nativeOnNetworkRegistration(false);
        }
        super.onDestroy();
    }

    private void dispatchDeeplink(Intent intent) {
        if (intent == null) {
            return;
        }
        String deeplink = intent.getStringExtra(CranposeNotifications.EXTRA_DEEPLINK);
        if (deeplink != null && !deeplink.isEmpty()) {
            intent.removeExtra(CranposeNotifications.EXTRA_DEEPLINK);
            nativeOnOpenedLink(deeplink);
        }
    }

    /**
     * Flattens the launching intent's extras for {@code cranpose_services::launch_args}.
     *
     * <p>A Cranpose app is a {@link NativeActivity}: it sees neither the environment of
     * the shell that ran {@code am start} nor the {@link Intent} itself, so debug and
     * instrumentation flags read from {@code std::env::var} silently return nothing on
     * device. This is the equivalent of {@code intent.extras.getBoolean(...)} in a
     * Compose activity — Rust calls it once at startup and it is pushed again from
     * {@link #onNewIntent}.
     *
     * <p>The whole {@link android.os.Bundle} crosses JNI as one string rather than one
     * call per extra. The first line is {@code 1} or {@code 0} for
     * {@code ApplicationInfo.FLAG_DEBUGGABLE}, followed by {@code \t} and the class name
     * of the component that the intent named when it named one; each following line is
     * {@code <type>\t<name>\t<value>} with {@code type} one of {@code b i l f s}. A launch
     * through an {@code <activity-alias>} names the alias, which lets the app tell its
     * entry points apart.
     * Extras Cranpose has no typed API for (arrays, {@code Parcelable}s, nested
     * bundles) are omitted rather than guessed at.
     */
    @SuppressWarnings("deprecation")
    public String cranposeEncodeLaunchArguments() {
        StringBuilder payload = new StringBuilder();
        payload.append(isCranposeDebuggableBuild() ? '1' : '0');
        Intent intent = getIntent();
        if (intent == null) {
            return payload.toString();
        }
        android.content.ComponentName component = intent.getComponent();
        if (component != null) {
            payload.append('\t').append(escapeLaunchArgument(component.getClassName()));
        }
        Bundle extras;
        try {
            extras = intent.getExtras();
        } catch (RuntimeException error) {
            // An extra whose class this process cannot unmarshal throws from
            // getExtras(); losing the launch arguments must not lose the launch.
            android.util.Log.w("cranpose", "launch intent extras are unreadable", error);
            return payload.toString();
        }
        if (extras == null) {
            return payload.toString();
        }
        for (String name : extras.keySet()) {
            Object value;
            try {
                value = extras.get(name);
            } catch (RuntimeException error) {
                continue;
            }
            appendLaunchArgument(payload, name, value);
        }
        return payload.toString();
    }

    /** {@code ApplicationInfo.FLAG_DEBUGGABLE} — the gate for app debug options. */
    private boolean isCranposeDebuggableBuild() {
        android.content.pm.ApplicationInfo info = getApplicationInfo();
        return info != null
                && (info.flags & android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0;
    }

    private static void appendLaunchArgument(StringBuilder payload, String name, Object value) {
        char kind;
        String encoded;
        if (value instanceof Boolean) {
            kind = 'b';
            encoded = ((Boolean) value) ? "1" : "0";
        } else if (value instanceof Integer || value instanceof Short || value instanceof Byte) {
            kind = 'i';
            encoded = Integer.toString(((Number) value).intValue());
        } else if (value instanceof Long) {
            kind = 'l';
            encoded = Long.toString((Long) value);
        } else if (value instanceof Float || value instanceof Double) {
            // `am start --ed` produces a Double; Cranpose types floats as f32.
            kind = 'f';
            encoded = Float.toString(((Number) value).floatValue());
        } else if (value instanceof CharSequence) {
            kind = 's';
            encoded = escapeLaunchArgument(value.toString());
        } else {
            return;
        }
        payload.append('\n').append(kind).append('\t')
                .append(escapeLaunchArgument(name)).append('\t').append(encoded);
    }

    /** Keeps the record separators out of names and values; {@code %} goes first. */
    private static String escapeLaunchArgument(String value) {
        return value.replace("%", "%25").replace("\t", "%09")
                .replace("\n", "%0A").replace("\r", "%0D");
    }

    /** The native loop asks: see {@link CranposeFirstComposition#begin}. */
    long cranposeBeginFirstComposition() {
        return cranposeFirstComposition.begin();
    }

    /** The native loop has composed the first frame. */
    void cranposeEndFirstComposition() {
        cranposeFirstComposition.end();
    }

    @Override
    public void onInputQueueCreated(android.view.InputQueue queue) {
        cranposeFirstComposition.holdBack(() -> super.onInputQueueCreated(queue));
    }

    @Override
    public void onInputQueueDestroyed(android.view.InputQueue queue) {
        cranposeFirstComposition.awaitLoop(() -> super.onInputQueueDestroyed(queue));
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        tellSurfaceBorder(holder);
        if (cranposeFirstComposition.holdBack(() -> super.surfaceCreated(holder))) {
            nativeOpenSurface(holder.getSurface());
        }
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        tellSurfaceBorder(holder);
        cranposeFirstComposition.holdBack(
                () -> super.surfaceChanged(holder, format, width, height));
    }

    @Override
    public void surfaceRedrawNeeded(SurfaceHolder holder) {
        cranposeFirstComposition.holdBack(() -> super.surfaceRedrawNeeded(holder));
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        cranposeFirstComposition.awaitLoop(() -> super.surfaceDestroyed(holder));
    }

    /**
     * Tells the native side how to move a touch, which is relative to the frame of
     * the window, into the surface. A free window has a border around its frame.
     *
     * <p>Runs before the surface itself is told, so the border is there when the
     * native side handles the surface. Both locations of a view leave out the same
     * scroll, so their difference is the border alone.
     */
    private void tellSurfaceBorder(SurfaceHolder holder) {
        if (Build.VERSION.SDK_INT >= 29) {
            View decor = getWindow().getDecorView();
            int[] inSurface = new int[2];
            int[] inWindow = new int[2];
            decor.getLocationInSurface(inSurface);
            decor.getLocationInWindow(inWindow);
            nativeOnSurfaceBorder(inSurface[0] - inWindow[0], inSurface[1] - inWindow[1]);
        } else {
            Rect frame = holder.getSurfaceFrame();
            nativeOnSurfaceFrame(frame.width(), frame.height());
        }
    }

    private void releaseDropPermissions() {
        if (cranposeDropPermissions != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            cranposeDropPermissions.release();
            cranposeDropPermissions = null;
        }
    }

    private int dragKindMask(ClipDescription desc) {
        if (desc == null) {
            return 0;
        }
        int mask = 0;
        int count = desc.getMimeTypeCount();
        for (int i = 0; i < count; i++) {
            String mime = desc.getMimeType(i);
            if (mime == null) {
                continue;
            }
            if (ClipDescription.MIMETYPE_TEXT_PLAIN.equals(mime)) {
                mask |= 1 << 1;
            } else if (ClipDescription.MIMETYPE_TEXT_HTML.equals(mime)) {
                mask |= 1 << 2;
            } else if (ClipDescription.MIMETYPE_TEXT_URILIST.equals(mime)) {
                mask |= 1 << 3;
            } else if (mime.startsWith("image/")) {
                mask |= (1 << 0) | (1 << 4);
            } else {
                mask |= 1 << 0;
            }
        }
        return mask;
    }

    private void installDragAndDropListener() {
        View content = findViewById(android.R.id.content);
        if (content == null) {
            content = getWindow().getDecorView();
        }
        if (content == null) {
            return;
        }
        content.setOnDragListener((view, event) -> {
            switch (event.getAction()) {
                case DragEvent.ACTION_DRAG_STARTED:
                    return event.getClipDescription() != null;
                case DragEvent.ACTION_DRAG_ENTERED:
                    cranposeDragHovers = true;
                    nativeOnDragHover(0, 0f, 0f, dragKindMask(event.getClipDescription()));
                    return true;
                case DragEvent.ACTION_DRAG_LOCATION:
                    nativeOnDragHover(
                            1, event.getX(), event.getY(), dragKindMask(event.getClipDescription()));
                    return true;
                case DragEvent.ACTION_DRAG_EXITED:
                    endDragHover();
                    return true;
                case DragEvent.ACTION_DROP: {
                    cranposeDragHovers = false;
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                        releaseDropPermissions();
                        cranposeDropPermissions = requestDragAndDropPermissions(event);
                    }
                    String[] payload = extractClipPayload(event.getClipData(), "dropped");
                    nativeOnDrop(event.getX(), event.getY(), payload[0], payload[1], payload[2]);
                    return true;
                }
                case DragEvent.ACTION_DRAG_ENDED:
                    if (cranposeOutgoingDragActive) {
                        cranposeOutgoingDragActive = false;
                        nativeOnOutgoingDragEnded(event.getResult());
                    }
                    endDragHover();
                    return true;
                default:
                    return false;
            }
        });
    }

    /** Reports the end of a hover once: the system sends ACTION_DRAG_ENDED after
     * a drop and to windows that the drag never entered. */
    private void endDragHover() {
        if (cranposeDragHovers) {
            cranposeDragHovers = false;
            nativeOnDragHover(2, 0f, 0f, 0);
        }
    }

    /** Starts an outgoing Android system drag operation carrying text, HTML, or a URI. */
    public boolean cranposeStartDragAndDrop(String text, String html, String uri) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) {
            return false;
        }
        if (uri != null && !uri.isEmpty()) {
            Uri dragged = Uri.parse(uri);
            if ("file".equalsIgnoreCase(dragged.getScheme())) {
                startFileDrag(dragged.getPath());
            } else {
                startSystemDrag(ClipData.newRawUri("Cranpose", dragged));
            }
        } else if (html != null && !html.isEmpty()) {
            startSystemDrag(ClipData.newHtmlText("Cranpose", text == null ? "" : text, html));
        } else if (text != null && !text.isEmpty()) {
            startSystemDrag(ClipData.newPlainText("Cranpose", text));
        } else {
            return false;
        }
        return true;
    }

    /** Drags the file at {@code path} as a {@code content://} URI of
     * {@link CranposeShareProvider}: Android throws at a {@code file://} URI that
     * leaves the application. */
    private void startFileDrag(final String path) {
        new Thread(() -> {
            try {
                java.io.File source = new java.io.File(String.valueOf(path));
                Uri uri = stageForSharing(
                        source.getName(), new java.io.FileInputStream(source));
                startSystemDrag(ClipData.newUri(getContentResolver(), "Cranpose", uri));
            } catch (IOException error) {
                android.util.Log.w("cranpose", "dragged file could not be read", error);
                nativeOnOutgoingDragEnded(false);
            }
        }).start();
    }

    private void startSystemDrag(final ClipData clip) {
        final int flags = View.DRAG_FLAG_GLOBAL | View.DRAG_FLAG_GLOBAL_URI_READ;
        runOnUiThread(() -> {
            View content = findViewById(android.R.id.content);
            if (content == null) {
                content = getWindow().getDecorView();
            }
            cranposeOutgoingDragActive = content.startDragAndDrop(
                    clip, new View.DragShadowBuilder(content), null, flags);
            if (!cranposeOutgoingDragActive) {
                nativeOnOutgoingDragEnded(false);
            }
        });
    }

    private void installInsetsListener() {
        final View decor = getWindow().getDecorView();
        decor.setOnApplyWindowInsetsListener((view, insets) -> {
            pushInsets(insets);
            return view.onApplyWindowInsets(insets);
        });
        decor.post(() -> {
            WindowInsets current = decor.getRootWindowInsets();
            if (current != null) {
                pushInsets(current);
            }
        });
    }

    @SuppressWarnings("deprecation")
    private void pushInsets(WindowInsets insets) {
        int left;
        int top;
        int right;
        int bottom;
        if (Build.VERSION.SDK_INT >= 30) {
            android.graphics.Insets bars = insets.getInsets(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            left = bars.left;
            top = bars.top;
            right = bars.right;
            bottom = bars.bottom;
        } else {
            left = insets.getSystemWindowInsetLeft();
            top = insets.getSystemWindowInsetTop();
            right = insets.getSystemWindowInsetRight();
            bottom = insets.getSystemWindowInsetBottom();
        }
        nativeOnInsetsChanged(left, top, right, bottom);
    }

    private boolean registerNetworkCallback() {
        ConnectivityManager manager =
                (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        if (manager == null) {
            nativeOnNetworkRegistration(false);
            return false;
        }
        pushNetworkStatus(manager);
        cranposeNetworkCallback = new ConnectivityManager.NetworkCallback() {
            @Override
            public void onCapabilitiesChanged(Network network, NetworkCapabilities capabilities) {
                pushNetworkStatus(manager);
            }

            @Override
            public void onLost(Network network) {
                pushNetworkStatus(manager);
            }

            @Override
            public void onAvailable(Network network) {
                pushNetworkStatus(manager);
            }
        };
        try {
            manager.registerDefaultNetworkCallback(cranposeNetworkCallback);
            nativeOnNetworkRegistration(true);
            return true;
        } catch (Exception ignored) {
            cranposeNetworkCallback = null;
            nativeOnNetworkRegistration(false);
            return false;
        }
    }

    public boolean cranposeEnsureNetworkCallback() {
        return cranposeNetworkCallback != null || registerNetworkCallback();
    }

    private void pushNetworkStatus(ConnectivityManager manager) {
        NetworkCapabilities capabilities;
        try {
            Network network = manager.getActiveNetwork();
            capabilities = network == null ? null : manager.getNetworkCapabilities(network);
        } catch (Exception ignored) {
            // A failed read observes nothing: the last report stands, and
            // before the first one the status stays unknown.
            return;
        }
        boolean online = capabilities != null
                && capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET);
        boolean metered = online
                && !capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED);
        nativeOnNetworkStatus(online, metered);
    }

    /** Performs haptic feedback ({@code kind} maps cranpose's HapticFeedback).
     * Called from Rust over JNI (any thread). */
    public void cranposeHaptic(final int kind) {
        runOnUiThread(() -> getWindow().getDecorView()
                .performHapticFeedback(CranposeHapticFeedback.constant(kind)));
    }

    /** The system vibrator, or {@code null} where the device has none. */
    private Vibrator cranposeVibrator() {
        try {
            if (Build.VERSION.SDK_INT >= 31) {
                VibratorManager manager =
                        (VibratorManager) getSystemService(Context.VIBRATOR_MANAGER_SERVICE);
                return manager == null ? null : manager.getDefaultVibrator();
            }
            return getSystemService(Vibrator.class);
        } catch (Exception ignored) {
            return null;
        }
    }

    /** Vibrates once for {@code durationMs} at {@code amplitude} (-1 for the
     * device default, otherwise 1..255). Called from Rust over JNI (any
     * thread); {@code VibrationEffect.createOneShot} needs API 26. */
    @SuppressWarnings("deprecation")
    public void cranposeHapticOneShot(final long durationMs, final int amplitude) {
        if (durationMs <= 0) {
            return;
        }
        final Vibrator vibrator = cranposeVibrator();
        if (vibrator == null || !vibrator.hasVibrator()) {
            return;
        }
        try {
            if (Build.VERSION.SDK_INT >= 26) {
                int level = amplitude < 0
                        ? VibrationEffect.DEFAULT_AMPLITUDE
                        : Math.max(1, Math.min(255, amplitude));
                vibrator.vibrate(VibrationEffect.createOneShot(durationMs, level));
            } else {
                vibrator.vibrate(durationMs);
            }
        } catch (Exception ignored) {
        }
    }

    /** Plays a vibration waveform: alternating durations in {@code timingsMs}
     * with a target amplitude each in {@code amplitudes} (0..255), looping back
     * to {@code repeat} (or -1 for a single pass). Called from Rust over JNI
     * (any thread); {@code VibrationEffect.createWaveform} needs API 26, and
     * pre-26 devices fall back to the timings alone. */
    @SuppressWarnings("deprecation")
    public void cranposeHapticWaveform(final long[] timingsMs, final int[] amplitudes,
            final int repeat) {
        if (timingsMs == null || amplitudes == null || timingsMs.length != amplitudes.length
                || timingsMs.length == 0) {
            return;
        }
        final Vibrator vibrator = cranposeVibrator();
        if (vibrator == null || !vibrator.hasVibrator()) {
            return;
        }
        final int index = repeat >= 0 && repeat < timingsMs.length ? repeat : -1;
        try {
            if (Build.VERSION.SDK_INT >= 26) {
                int[] levels = new int[amplitudes.length];
                for (int i = 0; i < amplitudes.length; i++) {
                    levels[i] = Math.max(0, Math.min(255, amplitudes[i]));
                }
                vibrator.vibrate(VibrationEffect.createWaveform(timingsMs, levels, index));
            } else {
                vibrator.vibrate(timingsMs, index);
            }
        } catch (Exception ignored) {
        }
    }

    /** Plays a predefined effect: 0 click, 1 double click, 2 tick, 3 heavy
     * click. Called from Rust over JNI (any thread);
     * {@code VibrationEffect.createPredefined} needs API 29, and older devices
     * fall back to a short one-shot of comparable weight. */
    public void cranposeHapticPredefined(final int effect) {
        final Vibrator vibrator = cranposeVibrator();
        if (vibrator == null || !vibrator.hasVibrator()) {
            return;
        }
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                int constant;
                switch (effect) {
                    case 1: constant = VibrationEffect.EFFECT_DOUBLE_CLICK; break;
                    case 2: constant = VibrationEffect.EFFECT_TICK; break;
                    case 3: constant = VibrationEffect.EFFECT_HEAVY_CLICK; break;
                    default: constant = VibrationEffect.EFFECT_CLICK; break;
                }
                vibrator.vibrate(VibrationEffect.createPredefined(constant));
            } else {
                long duration;
                switch (effect) {
                    case 1: duration = 40L; break;
                    case 2: duration = 8L; break;
                    case 3: duration = 50L; break;
                    default: duration = 20L; break;
                }
                cranposeHapticOneShot(duration, -1);
            }
        } catch (Exception ignored) {
        }
    }

    /** Stops any vibration in progress, including a repeating waveform.
     * Called from Rust over JNI (any thread). */
    public void cranposeHapticCancel() {
        final Vibrator vibrator = cranposeVibrator();
        if (vibrator == null) {
            return;
        }
        try {
            vibrator.cancel();
        } catch (Exception ignored) {
        }
    }

    /** Whether the vibrator reproduces amplitudes rather than treating every
     * non-zero level as full strength. Called from Rust over JNI (any thread);
     * blocks only for the duration of the query. */
    public boolean cranposeHapticHasAmplitudeControl() {
        final Vibrator vibrator = cranposeVibrator();
        if (vibrator == null || !vibrator.hasVibrator()) {
            return false;
        }
        try {
            return Build.VERSION.SDK_INT >= 26 && vibrator.hasAmplitudeControl();
        } catch (Exception ignored) {
            return false;
        }
    }

    /** Writes {@code text} to the system clipboard. Called from Rust over JNI. */
    public void cranposeClipboardSet(final String text) {
        runOnUiThread(() -> {
            ClipboardManager clipboard =
                    (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (clipboard != null) {
                clipboard.setPrimaryClip(ClipData.newPlainText("cranpose", text));
            }
        });
    }

    /** Reads the system clipboard's text (empty when unavailable). Blocks the
     * calling (native) thread briefly for the main-thread hop. */
    public String cranposeClipboardGet() {
        final String[] result = {""};
        final java.util.concurrent.CountDownLatch latch =
                new java.util.concurrent.CountDownLatch(1);
        runOnUiThread(() -> {
            try {
                ClipboardManager clipboard =
                        (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (clipboard != null && clipboard.hasPrimaryClip()) {
                    ClipData clip = clipboard.getPrimaryClip();
                    if (clip != null && clip.getItemCount() > 0) {
                        CharSequence text = clip.getItemAt(0).coerceToText(CranposeActivity.this);
                        if (text != null) {
                            result[0] = text.toString();
                        }
                    }
                }
            } finally {
                latch.countDown();
            }
        });
        try {
            latch.await(250, java.util.concurrent.TimeUnit.MILLISECONDS);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
        return result[0];
    }

    private String[] extractClipPayload(ClipData clip, String fallbackName) {
        StringBuilder text = new StringBuilder();
        StringBuilder html = new StringBuilder();
        StringBuilder uris = new StringBuilder();
        if (clip != null) {
            int count = clip.getItemCount();
            for (int i = 0; i < count; i++) {
                ClipData.Item item = clip.getItemAt(i);
                if (item == null) {
                    continue;
                }
                Uri uri = item.getUri();
                if (uri != null) {
                    String mime = getContentResolver().getType(uri);
                    if (mime == null) {
                        mime = "";
                    }
                    String name = "content".equalsIgnoreCase(uri.getScheme())
                            ? sanitize(displayName(uri, fallbackName))
                            : sanitize(uri.getLastPathSegment() == null
                                    ? fallbackName
                                    : uri.getLastPathSegment());
                    uris.append(uri.toString().replace('\t', ' ').replace('\n', ' '))
                            .append('\t')
                            .append(name.replace('\t', ' ').replace('\n', ' '))
                            .append('\t')
                            .append(mime.replace('\t', ' ').replace('\n', ' '))
                            .append('\n');
                }
                CharSequence itemText = item.getText();
                if (itemText != null && itemText.length() > 0) {
                    if (text.length() > 0) {
                        text.append('\n');
                    }
                    text.append(itemText);
                }
                String itemHtml = item.getHtmlText();
                if (itemHtml != null && !itemHtml.isEmpty() && html.length() == 0) {
                    html.append(itemHtml);
                }
            }
        }
        return new String[] { text.toString(), html.toString(), uris.toString() };
    }

    /** Reads text, HTML, and content URIs from the system clipboard as a 3-element
     * array {@code [text, html, encodedUris]}. Called from Rust over JNI. */
    public String[] cranposeClipboardGetRich() {
        final String[][] result = { new String[] { "", "", "" } };
        final java.util.concurrent.CountDownLatch latch =
                new java.util.concurrent.CountDownLatch(1);
        runOnUiThread(() -> {
            try {
                ClipboardManager clipboard =
                        (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (clipboard != null && clipboard.hasPrimaryClip()) {
                    ClipData clip = clipboard.getPrimaryClip();
                    if (clip != null && clip.getItemCount() > 0) {
                        String[] extracted = extractClipPayload(clip, "pasted");
                        if (extracted[0].isEmpty()
                                && extracted[1].isEmpty()
                                && extracted[2].isEmpty()) {
                            CharSequence coerced =
                                    clip.getItemAt(0).coerceToText(CranposeActivity.this);
                            if (coerced != null) {
                                extracted[0] = coerced.toString();
                            }
                        }
                        result[0] = extracted;
                    }
                }
            } finally {
                latch.countDown();
            }
        });
        try {
            latch.await(250, java.util.concurrent.TimeUnit.MILLISECONDS);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
        return result[0];
    }

    /** Writes plain text, HTML, or a staged local file to the system clipboard. */
    public boolean cranposeClipboardSetRich(
            final String text, final String html, final String filePath) {
        final boolean hasFile = filePath != null && !filePath.isEmpty();
        final boolean hasHtml = html != null && !html.isEmpty();
        final boolean hasText = text != null && !text.isEmpty();
        if (!hasFile && !hasHtml && !hasText) {
            return false;
        }
        if (hasFile) {
            try {
                java.io.File source = new java.io.File(filePath);
                Uri uri = stageForSharing(
                        source.getName(), new java.io.FileInputStream(source));
                runOnUiThread(() -> {
                    ClipboardManager clipboard =
                            (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                    if (clipboard != null) {
                        clipboard.setPrimaryClip(
                                ClipData.newUri(getContentResolver(), "cranpose", uri));
                    }
                });
                return true;
            } catch (IOException error) {
                android.util.Log.w("cranpose", "clipboard file write failed", error);
                return false;
            }
        }
        runOnUiThread(() -> {
            ClipboardManager clipboard =
                    (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (clipboard != null) {
                ClipData clip = hasHtml
                        ? ClipData.newHtmlText("cranpose", hasText ? text : "", html)
                        : ClipData.newPlainText("cranpose", text);
                clipboard.setPrimaryClip(clip);
            }
        });
        return true;
    }

    /** Encodes RGBA8 pixels to PNG and writes the staged URI to the system clipboard. */
    public boolean cranposeClipboardSetRgba(
            final int width, final int height, final byte[] rgba) {
        if (width <= 0 || height <= 0 || rgba == null || rgba.length != width * height * 4) {
            return false;
        }
        try {
            int count = width * height;
            int[] argb = new int[count];
            for (int i = 0; i < count; i++) {
                int base = i * 4;
                int r = rgba[base] & 0xFF;
                int g = rgba[base + 1] & 0xFF;
                int b = rgba[base + 2] & 0xFF;
                int a = rgba[base + 3] & 0xFF;
                argb[i] = (a << 24) | (r << 16) | (g << 8) | b;
            }
            android.graphics.Bitmap bitmap = android.graphics.Bitmap.createBitmap(
                    argb, width, height, android.graphics.Bitmap.Config.ARGB_8888);
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            boolean compressed = bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, out);
            bitmap.recycle();
            if (!compressed) {
                return false;
            }
            Uri uri = stageForSharing(
                    "pasted.png", new java.io.ByteArrayInputStream(out.toByteArray()));
            runOnUiThread(() -> {
                ClipboardManager clipboard =
                        (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (clipboard != null) {
                    clipboard.setPrimaryClip(
                            ClipData.newUri(getContentResolver(), "cranpose", uri));
                }
            });
            return true;
        } catch (Exception error) {
            android.util.Log.w("cranpose", "clipboard image write failed", error);
            return false;
        }
    }

    /** Copies {@code content} to the folder that {@link CranposeShareProvider}
     * serves and returns its {@code content://} URI. */
    private Uri stageForSharing(String fileName, InputStream content) throws IOException {
        java.io.File dir = new java.io.File(getCacheDir(), CranposeShareProvider.SHARE_DIR);
        //noinspection ResultOfMethodCallIgnored
        dir.mkdirs();
        java.io.File staged = new java.io.File(dir, sanitizeFileName(fileName));
        try (InputStream in = content;
                OutputStream out = new java.io.FileOutputStream(staged)) {
            byte[] block = new byte[64 * 1024];
            for (int read = in.read(block); read >= 0; read = in.read(block)) {
                out.write(block, 0, read);
            }
        }
        return CranposeShareProvider.uriFor(this, staged);
    }

    /** Stages {@code bytes} and presents the system share sheet. Called from
     * Rust over JNI. */
    public void cranposeShare(final String fileName, final String mimeType,
            final byte[] bytes, final String text) {
        new Thread(() -> {
            try {
                final Uri uri =
                        stageForSharing(fileName, new java.io.ByteArrayInputStream(bytes));
                runOnUiThread(() -> {
                    Intent send = new Intent(Intent.ACTION_SEND);
                    send.setType(mimeType);
                    send.putExtra(Intent.EXTRA_STREAM, uri);
                    if (text != null && !text.isEmpty()) {
                        send.putExtra(Intent.EXTRA_TEXT, text);
                        send.putExtra(Intent.EXTRA_SUBJECT, text);
                    }
                    send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                    startActivity(Intent.createChooser(send, null));
                });
            } catch (Exception error) {
                android.util.Log.w("cranpose", "share failed", error);
            }
        }).start();
    }

    @SuppressWarnings("deprecation")
    private static Uri incomingStream(Intent intent) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri.class);
        }
        return intent.getParcelableExtra(Intent.EXTRA_STREAM);
    }

    @SuppressWarnings("deprecation")
    private static ArrayList<Uri> incomingStreams(Intent intent) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri.class);
        }
        return intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
    }

    private String sanitizeFileName(String name) {
        String cleaned = name == null ? "file" : name.replaceAll("[/\\\\ ]", "_");
        return cleaned.isEmpty() ? "file" : cleaned;
    }

    /** Asks for POST_NOTIFICATIONS on Android 13+. Called from Rust over JNI. */
    public void cranposeNotifyRequestPermission() {
        if (Build.VERSION.SDK_INT >= 33
                && checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                        != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            runOnUiThread(() -> requestPermissions(
                    new String[] {"android.permission.POST_NOTIFICATIONS"},
                    REQ_NOTIFY_PERMISSION));
        }
    }

    /** Presents ACTION_CREATE_DOCUMENT so the user names a destination. The new
     * document's URI comes back through {@link #nativeOnDocumentCreated}; the
     * caller then streams into it with {@link #cranposeOpenUriWrite}. Called
     * from Rust over JNI. */
    public void cranposeCreateDocument(final long token, final String fileName,
            final String mimeType) {
        runOnUiThread(() -> {
            pendingToken = token;
            Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType(mimeType == null || mimeType.isEmpty()
                    ? "application/octet-stream"
                    : mimeType);
            intent.putExtra(Intent.EXTRA_TITLE, fileName);
            launch(intent, token, FLAG_SAVE);
        });
    }
    private final CranposeWebViews cranposeWebViews = new CranposeWebViews(this);

    public void cranposeUpdateWebView(long id, String url, boolean placed, float x, float y, float width, float height) {
        cranposeWebViews.update(id, url, placed, x, y, width, height);
    }

    public void cranposeSetWebViewInitScript(long id, String script) {
        cranposeWebViews.setInitScript(id, script);
    }

    public void cranposeEvalWebViewJs(long id, String script) {
        cranposeWebViews.evalJs(id, script);
    }

    public void cranposeRemoveWebView(long id) { cranposeWebViews.remove(id); }
}
