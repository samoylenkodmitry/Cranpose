package dev.cranpose.android;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.res.Configuration;
import android.inputmethodservice.InputMethodService;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.text.InputType;
import android.util.DisplayMetrics;
import android.view.Choreographer;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.view.inputmethod.SurroundingText;
import android.widget.FrameLayout;
import java.text.BreakIterator;

/**
 * The system keyboard of an application that names its board with
 * {@code AppLauncher::with_input_method}.
 *
 * <p>Its input view is a {@link SurfaceView}. Rust draws the board into the
 * view's surface on the GPU, on the main thread, once per {@link Choreographer}
 * frame while the board asks for frames. Touches go to Rust in physical
 * pixels. What the board types comes back through the static methods below,
 * which Rust calls on the main thread.
 */
public class CranposeInputMethodService extends InputMethodService
        implements SurfaceHolder.Callback2, Choreographer.FrameCallback {
    private static CranposeInputMethodService current;
    private static int selAnchorHint = -1;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable post = this::postFrame;
    private boolean framePosted;
    private boolean started;
    private boolean surfaceValid;
    private boolean surfaceWindowVisible;
    private SurfaceView surfaceView;
    private int bottomInset;

    private static native void nativeSurfaceChanged(Object surface, int width, int height, float density);
    private static native void nativeSurfaceDestroyed();
    private static native boolean nativeSurfaceRedrawNeeded();
    private static native long nativeFrame(long frameTimeNanos);
    private static native void nativeTouch(int pointer, int phase, float x, float y);
    private static native void nativeEditor(
            int inputType, int imeOptions, boolean capitalizeNext, boolean nextKeyboardKey, boolean start);
    private static native void nativeInsets(int left, int top, int right, int bottom, float density);
    private static native void nativeVisible(boolean visible);
    private static native float nativePreferredHeight(float screenWidth, float screenHeight);

    @Override
    public void onCreate() {
        super.onCreate();
        started = CranposeProcess.start(this);
        current = this;
    }

    @Override
    public void onDestroy() {
        surfaceValid = false;
        surfaceWindowVisible = false;
        if (started) {
            nativeSurfaceDestroyed();
        }
        if (current == this) {
            current = null;
        }
        Choreographer.getInstance().removeFrameCallback(this);
        handler.removeCallbacks(post);
        super.onDestroy();
    }

    @Override
    public boolean onEvaluateFullscreenMode() {
        return false;
    }

    @Override
    public View onCreateInputView() {
        surfaceValid = false;
        surfaceWindowVisible = false;
        FrameLayout frame = new FrameLayout(this);
        surfaceView = new SurfaceView(this) {
            @Override
            public boolean onTouchEvent(MotionEvent event) {
                return routeTouch(event);
            }

            @Override
            protected void onAttachedToWindow() {
                surfaceWindowVisible = getWindowVisibility() == View.VISIBLE;
                super.onAttachedToWindow();
            }

            @Override
            protected void onDetachedFromWindow() {
                surfaceWindowVisible = false;
                super.onDetachedFromWindow();
            }

            @Override
            protected void onWindowVisibilityChanged(int visibility) {
                surfaceWindowVisible = visibility == View.VISIBLE;
                super.onWindowVisibilityChanged(visibility);
            }
        };
        surfaceView.getHolder().addCallback(this);
        frame.addView(surfaceView, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, boardHeight()));
        // The board reaches under the navigation bar. The composition reads
        // the bar's height as its safe area and keeps its keys above it. With
        // gesture navigation the input window draws its own back and switcher
        // row, a tappable element taller than the bar.
        frame.setOnApplyWindowInsetsListener((view, insets) -> {
            int inset = Build.VERSION.SDK_INT >= 30
                    ? insets.getInsets(WindowInsets.Type.navigationBars()
                            | WindowInsets.Type.tappableElement()).bottom
                    : insets.getSystemWindowInsetBottom();
            if (inset != bottomInset) {
                bottomInset = inset;
                if (started) {
                    nativeInsets(0, 0, 0, inset, getResources().getDisplayMetrics().density);
                }
                resizeBoard();
            }
            return insets;
        });
        return frame;
    }

    @Override
    public void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        resizeBoard();
        if (started) {
            requestFrame();
        }
    }

    private void resizeBoard() {
        if (surfaceView != null) {
            ViewGroup.LayoutParams params = surfaceView.getLayoutParams();
            int height = boardHeight();
            if (params.height != height) {
                params.height = height;
                surfaceView.setLayoutParams(params);
            }
        }
    }

    // The board's height in pixels, the navigation bar below it included.
    private int boardHeight() {
        DisplayMetrics metrics = getResources().getDisplayMetrics();
        float density = metrics.density;
        if (!started) {
            return Math.round(260 * density) + bottomInset;
        }
        float logical = nativePreferredHeight(
                metrics.widthPixels / density, metrics.heightPixels / density);
        return Math.round(logical * density) + bottomInset;
    }

    @Override
    public void onStartInputView(EditorInfo info, boolean restarting) {
        super.onStartInputView(info, restarting);
        selAnchorHint = -1;
        if (started && isInputViewShown()) {
            ensureSurfaceAttached();
            nativeVisible(true);
        }
        sendEditor(true);
    }

    @Override
    public void onUpdateSelection(int oldSelStart, int oldSelEnd, int newSelStart, int newSelEnd,
            int candidatesStart, int candidatesEnd) {
        super.onUpdateSelection(oldSelStart, oldSelEnd, newSelStart, newSelEnd,
                candidatesStart, candidatesEnd);
        if (newSelStart == newSelEnd) {
            selAnchorHint = -1;
        }
        sendEditor(false);
    }

    @Override
    public void onWindowShown() {
        super.onWindowShown();
        if (started) {
            ensureSurfaceAttached();
            nativeVisible(true);
            requestFrame();
        }
    }

    @Override
    public void onWindowHidden() {
        if (started) {
            nativeVisible(false);
        }
        super.onWindowHidden();
    }

    private void ensureSurfaceAttached() {
        if (surfaceView == null) {
            return;
        }
        // On Android 15+, InputMethodService.hideWindow() dispatches View.GONE
        // directly to the input view while leaving the IME window's AttachInfo
        // visibility VISIBLE during its ~500 ms hide grace period. SurfaceView
        // caches mWindowVisibility=false and destroys its surface; if the
        // keyboard reopens before the window tears down (e.g. switching
        // between two apps with the keyboard open), ViewRootImpl sees no
        // visibility transition and never dispatches View.VISIBLE again,
        // leaving the SurfaceView surface destroyed. Re-dispatch View.VISIBLE
        // whenever the window is actually visible so SurfaceView recreates it.
        if (!surfaceWindowVisible
                && surfaceView.isAttachedToWindow()
                && surfaceView.getWindowVisibility() == View.VISIBLE) {
            surfaceView.dispatchWindowVisibilityChanged(View.VISIBLE);
        }
        if (surfaceValid) {
            return;
        }
        SurfaceHolder holder = surfaceView.getHolder();
        Surface surface = holder.getSurface();
        int width = surfaceView.getWidth();
        int height = surfaceView.getHeight();
        if (surface != null && surface.isValid() && width > 0 && height > 0) {
            surfaceValid = true;
            nativeSurfaceChanged(surface, width, height, getResources().getDisplayMetrics().density);
        } else if (surfaceView.isAttachedToWindow()
                && surfaceView.getWindowVisibility() == View.VISIBLE
                && surfaceView.getVisibility() == View.VISIBLE) {
            surfaceView.requestLayout();
        }
    }

    // Whether the board should show a key for the next keyboard: Android
    // asks for one while another keyboard is on to switch to.
    private boolean offersNextKeyboard() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            return shouldOfferSwitchingToNextInputMethod();
        }
        InputMethodManager manager = getSystemService(InputMethodManager.class);
        return manager != null
                && getWindow().getWindow() != null
                && manager.shouldOfferSwitchingToNextInputMethod(getWindow().getWindow().getAttributes().token);
    }

    // Tells the board about the focused field. `start` says that the field
    // just took the keyboard.
    private void sendEditor(boolean start) {
        EditorInfo info = getCurrentInputEditorInfo();
        if (!started || info == null) {
            return;
        }
        InputConnection connection = getCurrentInputConnection();
        boolean capitalize = connection != null
                && (info.inputType & InputType.TYPE_MASK_CLASS) == InputType.TYPE_CLASS_TEXT
                && connection.getCursorCapsMode(info.inputType) != 0;
        nativeEditor(info.inputType, info.imeOptions, capitalize, offersNextKeyboard(), start);
        requestFrame();
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {}

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        Surface surface = holder.getSurface();
        if (started && surface != null && surface.isValid() && width > 0 && height > 0) {
            surfaceValid = true;
            nativeSurfaceChanged(surface, width, height,
                    getResources().getDisplayMetrics().density);
            requestFrame();
        }
    }

    @Override
    public void surfaceRedrawNeeded(SurfaceHolder holder) {
        if (!started) {
            return;
        }
        ensureSurfaceAttached();
        if (surfaceValid && nativeSurfaceRedrawNeeded()) {
            requestFrame();
        }
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        surfaceValid = false;
        if (started) {
            nativeSurfaceDestroyed();
        }
    }

    @Override
    public void doFrame(long frameTimeNanos) {
        framePosted = false;
        if (!started) {
            return;
        }
        long next = nativeFrame(frameTimeNanos);
        if (next == 0) {
            postFrame();
        } else if (next > 0) {
            handler.postDelayed(post, next);
        }
    }

    private void postFrame() {
        if (!framePosted) {
            framePosted = true;
            Choreographer.getInstance().postFrameCallback(this);
        }
    }

    private boolean routeTouch(MotionEvent event) {
        if (!started) {
            return false;
        }
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN:
                sendTouch(event, event.getActionIndex(), 0);
                break;
            case MotionEvent.ACTION_MOVE:
                for (int index = 0; index < event.getPointerCount(); index++) {
                    sendTouch(event, index, 1);
                }
                break;
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP:
                sendTouch(event, event.getActionIndex(), 2);
                break;
            case MotionEvent.ACTION_CANCEL:
                for (int index = 0; index < event.getPointerCount(); index++) {
                    sendTouch(event, index, 3);
                }
                break;
            default:
                return false;
        }
        postFrame();
        return true;
    }

    private static void sendTouch(MotionEvent event, int index, int phase) {
        nativeTouch(event.getPointerId(index), phase, event.getX(index), event.getY(index));
    }

    /** Asks for a frame; Rust calls it from any thread when the board changes. */
    static void requestFrame() {
        CranposeInputMethodService service = current;
        if (service != null) {
            service.handler.post(service.post);
        }
    }

    /** Inserts {@code text} at the cursor, replacing the selection. */
    static void commitText(String text) {
        selAnchorHint = -1;
        InputConnection connection = connection();
        if (connection != null) {
            connection.commitText(text, 1);
        }
    }

    /**
     * Deletes the selection, or the character before the cursor. A field that
     * shows no text to the keyboard gets the delete key itself.
     */
    static void deleteBackward() {
        selAnchorHint = -1;
        CranposeInputMethodService service = current;
        InputConnection connection = connection();
        if (service == null || connection == null) {
            return;
        }
        CharSequence selected = connection.getSelectedText(0);
        if (selected != null && selected.length() > 0) {
            connection.commitText("", 1);
            return;
        }
        CharSequence before = connection.getTextBeforeCursor(2, 0);
        if (before == null || before.length() == 0) {
            service.sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL);
            return;
        }
        int count = before.length() == 2
                && Character.isSurrogatePair(before.charAt(0), before.charAt(1)) ? 2 : 1;
        connection.deleteSurroundingText(count, 0);
    }

    /**
     * Runs the field's action, such as search or send, or sends the enter
     * key when the field takes several lines or names no action.
     */
    static void performImeAction() {
        CranposeInputMethodService service = current;
        if (service != null && !service.sendDefaultEditorAction(true)) {
            service.sendKeyChar('\n');
        }
    }

    /**
     * Hands over to the next keyboard the person enabled, or shows the list
     * of keyboards when the system names no next one.
     */
    static void switchToNextKeyboard() {
        CranposeInputMethodService service = current;
        if (service == null) {
            return;
        }
        if (Build.VERSION.SDK_INT >= 28 && service.switchToNextInputMethod(false)) {
            return;
        }
        InputMethodManager manager = service.getSystemService(InputMethodManager.class);
        if (manager != null) {
            manager.showInputMethodPicker();
        }
    }

    /** The text before the cursor, at most {@code max} UTF-16 units of it, or null. */
    static String textBeforeCursor(int max) {
        InputConnection connection = connection();
        if (connection == null) {
            return null;
        }
        CharSequence text = connection.getTextBeforeCursor(max, 0);
        return text == null ? null : text.toString();
    }

    /** The text after the cursor, at most {@code max} UTF-16 units of it, or null. */
    static String textAfterCursor(int max) {
        InputConnection connection = connection();
        if (connection == null) {
            return null;
        }
        CharSequence text = connection.getTextAfterCursor(max, 0);
        return text == null ? null : text.toString();
    }

    /** The currently selected text in the field, or null when nothing is selected. */
    static String selectedText() {
        InputConnection connection = connection();
        if (connection == null) {
            return null;
        }
        CharSequence text = connection.getSelectedText(0);
        return (text == null || text.length() == 0) ? null : text.toString();
    }

    /** Deletes {@code before} code points before the cursor and {@code after} after it. */
    static void deleteSurroundingText(int before, int after) {
        selAnchorHint = -1;
        InputConnection connection = connection();
        if (connection == null || (before <= 0 && after <= 0)) {
            return;
        }
        if (connection.deleteSurroundingTextInCodePoints(before, after)) {
            return;
        }
        // Fallback for custom or legacy InputConnections that reject or omit
        // deleteSurroundingTextInCodePoints: convert code points to UTF-16 units.
        int utf16Before = utf16UnitsBefore(connection, before);
        int utf16After = utf16UnitsAfter(connection, after);
        if ((utf16Before > 0 || utf16After > 0)
                && connection.deleteSurroundingText(utf16Before, utf16After)) {
            return;
        }
        if (before > 0) {
            CranposeInputMethodService service = current;
            if (service != null) {
                service.sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL);
            }
        }
    }

    private static int utf16UnitsBefore(InputConnection connection, int codePoints) {
        if (codePoints <= 0) {
            return 0;
        }
        int fetch = codePoints <= Integer.MAX_VALUE / 2 ? codePoints * 2 : Integer.MAX_VALUE;
        CharSequence text = connection.getTextBeforeCursor(fetch, 0);
        if (text == null || text.length() == 0) {
            return codePoints;
        }
        int idx = text.length();
        int remaining = codePoints;
        while (idx > 0 && remaining > 0) {
            idx--;
            if (idx > 0 && Character.isLowSurrogate(text.charAt(idx))
                    && Character.isHighSurrogate(text.charAt(idx - 1))) {
                idx--;
            }
            remaining--;
        }
        return text.length() - idx;
    }

    private static int utf16UnitsAfter(InputConnection connection, int codePoints) {
        if (codePoints <= 0) {
            return 0;
        }
        int fetch = codePoints <= Integer.MAX_VALUE / 2 ? codePoints * 2 : Integer.MAX_VALUE;
        CharSequence text = connection.getTextAfterCursor(fetch, 0);
        if (text == null || text.length() == 0) {
            return codePoints;
        }
        int len = text.length();
        int idx = 0;
        int remaining = codePoints;
        while (idx < len && remaining > 0) {
            if (idx + 1 < len && Character.isHighSurrogate(text.charAt(idx))
                    && Character.isLowSurrogate(text.charAt(idx + 1))) {
                idx += 2;
            } else {
                idx++;
            }
            remaining--;
        }
        return idx;
    }

    /**
     * Moves the cursor {@code offset} characters, back when negative, clamped
     * strictly inside the field so DPAD focus search can never jump focus away
     * and hide the cursor at the end or start of the text.
     */
    static void moveCursor(int offset) {
        selAnchorHint = -1;
        CranposeInputMethodService service = current;
        InputConnection connection = connection();
        if (service == null || connection == null || offset == 0) {
            return;
        }
        int want = Math.abs(offset);
        if (Build.VERSION.SDK_INT >= 31) {
            int span = Math.max(want * 8, 64);
            SurroundingText surrounding = connection.getSurroundingText(span, span, 0);
            if (surrounding != null && surrounding.getOffset() >= 0) {
                String text = surrounding.getText().toString();
                int selStart = Math.max(0, Math.min(surrounding.getSelectionStart(), text.length()));
                int selEnd = Math.max(0, Math.min(surrounding.getSelectionEnd(), text.length()));
                boolean hasSelection = selStart != selEnd;
                int anchor = offset > 0 ? Math.max(selStart, selEnd) : Math.min(selStart, selEnd);
                int steps = hasSelection ? want - 1 : want;
                int target = stepGraphemes(text, anchor, offset > 0 ? steps : -steps);
                if (!hasSelection && target == anchor) {
                    return;
                }
                int absolute = surrounding.getOffset() + target;
                if (connection.setSelection(absolute, absolute)) {
                    return;
                }
            }
        }
        CharSequence selected = connection.getSelectedText(0);
        boolean hasSelection = selected != null && selected.length() > 0;
        CharSequence side = offset > 0
                ? connection.getTextAfterCursor(want * 8, 0)
                : connection.getTextBeforeCursor(want * 8, 0);
        if (side != null) {
            int avail = countGraphemes(side.toString()) + (hasSelection ? 1 : 0);
            want = Math.min(want, avail);
        }
        int key = offset < 0 ? KeyEvent.KEYCODE_DPAD_LEFT : KeyEvent.KEYCODE_DPAD_RIGHT;
        for (int step = 0; step < want; step++) {
            service.sendDownUpKeyEvents(key);
        }
    }

    private static int safeVerticalDpadSteps(String text, int base, int pos, int lines, int window) {
        String side = lines < 0 ? text.substring(0, pos) : text.substring(pos);
        int nlSide = countNewlines(side);
        boolean truncated = lines < 0 ? base > 0 : side.length() >= window;
        return truncated ? Math.abs(lines) : Math.min(Math.abs(lines), nlSide);
    }

    /**
     * Moves the cursor vertically by {@code lines} lines (negative = up,
     * positive = down), skipping single-line fields and clamping strictly
     * inside the field so focus can never leave the editor.
     */
    static void moveCursorLines(int lines) {
        selAnchorHint = -1;
        CranposeInputMethodService service = current;
        InputConnection connection = connection();
        if (service == null || connection == null || lines == 0) {
            return;
        }
        final int window = 2048;
        EditorInfo info = service.getCurrentInputEditorInfo();
        boolean multiFlag = info == null
                || info.inputType == InputType.TYPE_NULL
                || ((info.inputType & InputType.TYPE_MASK_CLASS) == InputType.TYPE_CLASS_TEXT
                        && (info.inputType
                                & (InputType.TYPE_TEXT_FLAG_MULTI_LINE
                                        | InputType.TYPE_TEXT_FLAG_IME_MULTI_LINE)) != 0);
        int want = Math.abs(lines);
        int key = lines < 0 ? KeyEvent.KEYCODE_DPAD_UP : KeyEvent.KEYCODE_DPAD_DOWN;
        if (Build.VERSION.SDK_INT >= 31) {
            SurroundingText surrounding = connection.getSurroundingText(window, window, 0);
            if (surrounding != null && surrounding.getOffset() >= 0) {
                String text = surrounding.getText().toString();
                if (!multiFlag && text.indexOf('\n') < 0) {
                    return;
                }
                int selStart = Math.max(0, Math.min(surrounding.getSelectionStart(), text.length()));
                int selEnd = Math.max(0, Math.min(surrounding.getSelectionEnd(), text.length()));
                int cur = lines < 0 ? Math.min(selStart, selEnd) : Math.max(selStart, selEnd);
                int safeSteps = safeVerticalDpadSteps(text, surrounding.getOffset(), cur, lines, window);
                if (safeSteps > 0) {
                    for (int step = 0; step < safeSteps; step++) {
                        service.sendDownUpKeyEvents(key);
                    }
                    return;
                }
                int target = verticalTargetIndex(text, cur, lines);
                if (target == cur && selStart == selEnd) {
                    return;
                }
                int absolute = surrounding.getOffset() + target;
                if (connection.setSelection(absolute, absolute)) {
                    return;
                }
            }
        }
        CharSequence side = lines < 0
                ? connection.getTextBeforeCursor(window, 0)
                : connection.getTextAfterCursor(window, 0);
        if (side == null) {
            return;
        }
        int nlSide = countNewlines(side);
        if (!multiFlag && nlSide == 0) {
            CharSequence other = lines < 0
                    ? connection.getTextAfterCursor(window, 0)
                    : connection.getTextBeforeCursor(window, 0);
            if (other == null || countNewlines(other) == 0) {
                return;
            }
        }
        int steps = side.length() >= window ? want : Math.min(want, nlSide);
        for (int step = 0; step < steps; step++) {
            service.sendDownUpKeyEvents(key);
        }
    }

    /** Extends or shrinks the active text selection horizontally by {@code offset} graphemes. */
    static void extendSelection(int offset) {
        InputConnection connection = connection();
        if (connection == null || offset == 0) {
            return;
        }
        int want = Math.abs(offset);
        if (Build.VERSION.SDK_INT >= 31) {
            int span = Math.max(want * 8, 128);
            SurroundingText surrounding = connection.getSurroundingText(span, span, 0);
            if (surrounding != null && surrounding.getOffset() >= 0) {
                String text = surrounding.getText().toString();
                int base = surrounding.getOffset();
                int selStart = Math.max(0, Math.min(surrounding.getSelectionStart(), text.length()));
                int selEnd = Math.max(0, Math.min(surrounding.getSelectionEnd(), text.length()));
                int absStart = base + selStart;
                int absEnd = base + selEnd;
                int anchorAbs;
                int focusLocal;
                if (selStart == selEnd) {
                    anchorAbs = absStart;
                    focusLocal = selEnd;
                } else if (selAnchorHint == absStart) {
                    anchorAbs = absStart;
                    focusLocal = selEnd;
                } else if (selAnchorHint == absEnd) {
                    anchorAbs = absEnd;
                    focusLocal = selStart;
                } else {
                    anchorAbs = absStart;
                    focusLocal = selEnd;
                }
                int nextLocal = stepGraphemes(text, focusLocal, offset > 0 ? want : -want);
                int nextAbs = base + nextLocal;
                selAnchorHint = anchorAbs == nextAbs ? -1 : anchorAbs;
                if (connection.setSelection(anchorAbs, nextAbs)) {
                    return;
                }
            }
        }
        int key = offset < 0 ? KeyEvent.KEYCODE_DPAD_LEFT : KeyEvent.KEYCODE_DPAD_RIGHT;
        int meta = KeyEvent.META_SHIFT_ON | KeyEvent.META_SHIFT_LEFT_ON;
        for (int step = 0; step < want; step++) {
            dispatchKeyEvent(connection, key, meta);
        }
    }

    /** Extends or shrinks the active text selection vertically by {@code lines} lines. */
    static void extendSelectionLines(int lines) {
        CranposeInputMethodService service = current;
        InputConnection connection = connection();
        if (service == null || connection == null || lines == 0) {
            return;
        }
        int key = lines < 0 ? KeyEvent.KEYCODE_DPAD_UP : KeyEvent.KEYCODE_DPAD_DOWN;
        int meta = KeyEvent.META_SHIFT_ON | KeyEvent.META_SHIFT_LEFT_ON;
        if (Build.VERSION.SDK_INT >= 31) {
            final int window = 2048;
            SurroundingText surrounding = connection.getSurroundingText(window, window, 0);
            if (surrounding != null && surrounding.getOffset() >= 0) {
                String text = surrounding.getText().toString();
                int base = surrounding.getOffset();
                int selStart = Math.max(0, Math.min(surrounding.getSelectionStart(), text.length()));
                int selEnd = Math.max(0, Math.min(surrounding.getSelectionEnd(), text.length()));
                int absStart = base + selStart;
                int absEnd = base + selEnd;
                int anchorAbs;
                int focusLocal;
                if (selStart == selEnd) {
                    anchorAbs = absStart;
                    focusLocal = selEnd;
                } else if (selAnchorHint == absStart) {
                    anchorAbs = absStart;
                    focusLocal = selEnd;
                } else if (selAnchorHint == absEnd) {
                    anchorAbs = absEnd;
                    focusLocal = selStart;
                } else {
                    anchorAbs = absStart;
                    focusLocal = selEnd;
                }
                int safeSteps = safeVerticalDpadSteps(text, base, focusLocal, lines, window);
                if (safeSteps > 0) {
                    selAnchorHint = anchorAbs;
                    for (int step = 0; step < safeSteps; step++) {
                        dispatchKeyEvent(connection, key, meta);
                    }
                    return;
                }
                int nextLocal = verticalTargetIndex(text, focusLocal, lines);
                int nextAbs = base + nextLocal;
                selAnchorHint = anchorAbs == nextAbs ? -1 : anchorAbs;
                if (connection.setSelection(anchorAbs, nextAbs)) {
                    return;
                }
            }
        }
        for (int step = 0; step < Math.abs(lines); step++) {
            dispatchKeyEvent(connection, key, meta);
        }
    }

    /** Selects all text in the focused field. */
    static void selectAll() {
        selAnchorHint = -1;
        InputConnection connection = connection();
        if (connection != null) {
            connection.performContextMenuAction(android.R.id.selectAll);
        }
    }

    private static int stepGraphemes(String text, int start, int steps) {
        if (steps == 0 || text.isEmpty()) {
            return start;
        }
        BreakIterator boundary = BreakIterator.getCharacterInstance();
        boundary.setText(text);
        int pos = start;
        if (steps > 0) {
            for (int i = 0; i < steps && pos < text.length(); i++) {
                int next = boundary.following(pos);
                if (next == BreakIterator.DONE) {
                    return text.length();
                }
                pos = next;
            }
        } else {
            for (int i = 0; i < -steps && pos > 0; i++) {
                int prev = boundary.preceding(pos);
                if (prev == BreakIterator.DONE) {
                    return 0;
                }
                pos = prev;
            }
        }
        return pos;
    }

    private static int countGraphemes(String text) {
        if (text.isEmpty()) {
            return 0;
        }
        BreakIterator boundary = BreakIterator.getCharacterInstance();
        boundary.setText(text);
        int count = 0;
        while (boundary.next() != BreakIterator.DONE) {
            count++;
        }
        return count;
    }

    private static int countNewlines(CharSequence text) {
        int count = 0;
        for (int i = 0; i < text.length(); i++) {
            if (text.charAt(i) == '\n') {
                count++;
            }
        }
        return count;
    }

    private static int verticalTargetIndex(String text, int startPos, int lines) {
        final int softWrap = 36;
        int curLineStart = lineStart(text, startPos);
        int curLineEnd = lineEnd(text, startPos);
        int curLen = curLineEnd - curLineStart;
        int startCol = startPos - curLineStart;
        int desiredCol = curLen > softWrap ? (startCol % softWrap) : startCol;
        int pos = startPos;
        int steps = Math.abs(lines);
        for (int i = 0; i < steps; i++) {
            int next;
            if (lines < 0) {
                int ls = lineStart(text, pos);
                int le = lineEnd(text, pos);
                int col = pos - ls;
                if (le - ls > softWrap && col >= softWrap) {
                    int prevRow = (col / softWrap) - 1;
                    next = ls + prevRow * softWrap + Math.min(desiredCol, softWrap - 1);
                } else if (ls == 0) {
                    next = pos;
                } else {
                    int prevNl = ls - 1;
                    int prevStart = lineStart(text, prevNl);
                    int prevLen = prevNl - prevStart;
                    if (prevLen <= softWrap) {
                        next = prevStart + Math.min(desiredCol, prevLen);
                    } else {
                        int lastRow = (prevLen - 1) / softWrap;
                        next = Math.min(prevStart + lastRow * softWrap + desiredCol, prevNl);
                    }
                }
            } else {
                int ls = lineStart(text, pos);
                int le = lineEnd(text, pos);
                int col = pos - ls;
                int nextRowStart = ls + (col / softWrap + 1) * softWrap;
                if (nextRowStart < le) {
                    next = Math.min(nextRowStart + desiredCol, le);
                } else if (le == text.length()) {
                    next = pos;
                } else {
                    int nextStart = le + 1;
                    int nextEnd = lineEnd(text, nextStart);
                    next = nextStart + Math.min(desiredCol, nextEnd - nextStart);
                }
            }
            if (next == pos) {
                break;
            }
            pos = next;
        }
        if (pos == startPos) {
            return startPos;
        }
        BreakIterator boundary = BreakIterator.getCharacterInstance();
        boundary.setText(text);
        if (!boundary.isBoundary(pos)) {
            int snapped = boundary.preceding(pos);
            if (snapped != BreakIterator.DONE) {
                pos = snapped;
            }
        }
        return pos;
    }

    private static int lineStart(String text, int pos) {
        int nl = text.lastIndexOf('\n', pos - 1);
        return nl < 0 ? 0 : nl + 1;
    }

    private static int lineEnd(String text, int pos) {
        int nl = text.indexOf('\n', pos);
        return nl < 0 ? text.length() : nl;
    }

    /** Dispatches a hardware or terminal special key with modifier bits (1=Ctrl, 2=Alt, 4=Shift, 8=Meta). */
    static void sendSpecialKey(int keyKind, int modBits) {
        InputConnection connection = connection();
        if (connection == null) {
            return;
        }
        int keyCode = specialKeyCode(keyKind);
        if (keyCode == KeyEvent.KEYCODE_UNKNOWN) {
            return;
        }
        dispatchKeyEvent(connection, keyCode, metaStateFromBits(modBits));
    }

    /** Dispatches a character with modifier bits (1=Ctrl, 2=Alt, 4=Shift, 8=Meta) for terminal/desktop apps. */
    static void sendModifiedChar(int codePoint, int modBits) {
        InputConnection connection = connection();
        if (connection == null) {
            return;
        }
        int meta = metaStateFromBits(modBits);
        int keyCode = asciiKeyCode(codePoint);
        if (keyCode != KeyEvent.KEYCODE_UNKNOWN && meta != 0) {
            dispatchKeyEvent(connection, keyCode, meta);
            return;
        }
        int ch = codePoint;
        if ((modBits & 1) != 0) {
            int upper = Character.toUpperCase(codePoint);
            if (upper >= '@' && upper <= '_') {
                ch = upper & 0x1f;
            }
        } else if ((modBits & 4) != 0) {
            ch = Character.toUpperCase(codePoint);
        }
        String text = new String(Character.toChars(ch));
        if ((modBits & 2) != 0) {
            text = "\u001b" + text;
        }
        connection.commitText(text, 1);
    }

    private static void dispatchKeyEvent(InputConnection connection, int keyCode, int metaState) {
        long now = SystemClock.uptimeMillis();
        int flags = KeyEvent.FLAG_SOFT_KEYBOARD | KeyEvent.FLAG_KEEP_TOUCH_MODE;
        connection.sendKeyEvent(new KeyEvent(
                now, now, KeyEvent.ACTION_DOWN, keyCode, 0, metaState,
                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, flags));
        connection.sendKeyEvent(new KeyEvent(
                now, now, KeyEvent.ACTION_UP, keyCode, 0, metaState,
                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, flags));
    }

    private static int metaStateFromBits(int modBits) {
        int meta = 0;
        if ((modBits & 1) != 0) {
            meta |= KeyEvent.META_CTRL_ON | KeyEvent.META_CTRL_LEFT_ON;
        }
        if ((modBits & 2) != 0) {
            meta |= KeyEvent.META_ALT_ON | KeyEvent.META_ALT_LEFT_ON;
        }
        if ((modBits & 4) != 0) {
            meta |= KeyEvent.META_SHIFT_ON | KeyEvent.META_SHIFT_LEFT_ON;
        }
        if ((modBits & 8) != 0) {
            meta |= KeyEvent.META_META_ON | KeyEvent.META_META_LEFT_ON;
        }
        return meta;
    }

    private static int specialKeyCode(int keyKind) {
        switch (keyKind) {
            case 0: return KeyEvent.KEYCODE_ESCAPE;
            case 1: return KeyEvent.KEYCODE_TAB;
            case 2: return KeyEvent.KEYCODE_FORWARD_DEL;
            case 3: return KeyEvent.KEYCODE_DPAD_UP;
            case 4: return KeyEvent.KEYCODE_DPAD_DOWN;
            case 5: return KeyEvent.KEYCODE_DPAD_LEFT;
            case 6: return KeyEvent.KEYCODE_DPAD_RIGHT;
            case 7: return KeyEvent.KEYCODE_MOVE_HOME;
            case 8: return KeyEvent.KEYCODE_MOVE_END;
            case 9: return KeyEvent.KEYCODE_PAGE_UP;
            case 10: return KeyEvent.KEYCODE_PAGE_DOWN;
            case 11: return KeyEvent.KEYCODE_F1;
            case 12: return KeyEvent.KEYCODE_F2;
            case 13: return KeyEvent.KEYCODE_F3;
            case 14: return KeyEvent.KEYCODE_F4;
            case 15: return KeyEvent.KEYCODE_F5;
            case 16: return KeyEvent.KEYCODE_F6;
            case 17: return KeyEvent.KEYCODE_F7;
            case 18: return KeyEvent.KEYCODE_F8;
            case 19: return KeyEvent.KEYCODE_F9;
            case 20: return KeyEvent.KEYCODE_F10;
            case 21: return KeyEvent.KEYCODE_F11;
            case 22: return KeyEvent.KEYCODE_F12;
            case 23: return KeyEvent.KEYCODE_INSERT;
            default: return KeyEvent.KEYCODE_UNKNOWN;
        }
    }

    private static int asciiKeyCode(int codePoint) {
        int lower = Character.toLowerCase(codePoint);
        if (lower >= 'a' && lower <= 'z') {
            return KeyEvent.KEYCODE_A + (lower - 'a');
        }
        if (lower >= '0' && lower <= '9') {
            return KeyEvent.KEYCODE_0 + (lower - '0');
        }
        switch (lower) {
            case ' ': return KeyEvent.KEYCODE_SPACE;
            case '-': return KeyEvent.KEYCODE_MINUS;
            case '=': return KeyEvent.KEYCODE_EQUALS;
            case '[': return KeyEvent.KEYCODE_LEFT_BRACKET;
            case ']': return KeyEvent.KEYCODE_RIGHT_BRACKET;
            case '\\': return KeyEvent.KEYCODE_BACKSLASH;
            case ';': return KeyEvent.KEYCODE_SEMICOLON;
            case '\'': return KeyEvent.KEYCODE_APOSTROPHE;
            case ',': return KeyEvent.KEYCODE_COMMA;
            case '.': return KeyEvent.KEYCODE_PERIOD;
            case '/': return KeyEvent.KEYCODE_SLASH;
            case '`': return KeyEvent.KEYCODE_GRAVE;
            default: return KeyEvent.KEYCODE_UNKNOWN;
        }
    }

    /** The text of the clipboard's first item, or null when it holds none. */
    static String clipboardText() {
        CranposeInputMethodService service = current;
        ClipboardManager manager = service == null ? null : service.getSystemService(ClipboardManager.class);
        if (manager == null || !manager.hasPrimaryClip()) {
            return null;
        }
        ClipData clip = manager.getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) {
            return null;
        }
        CharSequence text = clip.getItemAt(0).coerceToText(service);
        return text == null ? null : text.toString();
    }

    /** Puts {@code text} on the clipboard. */
    static void setClipboardText(String text) {
        CranposeInputMethodService service = current;
        ClipboardManager manager = service == null ? null : service.getSystemService(ClipboardManager.class);
        if (manager != null) {
            manager.setPrimaryClip(ClipData.newPlainText("text", text));
        }
    }

    /** Hides the keyboard. */
    static void hide() {
        CranposeInputMethodService service = current;
        if (service != null) {
            service.requestHideSelf(0);
        }
    }

    /** Re-queries preferred height and resizes the input view immediately. */
    static void refreshHeight() {
        CranposeInputMethodService service = current;
        if (service == null) {
            return;
        }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            service.resizeBoard();
        } else {
            service.handler.post(service::resizeBoard);
        }
    }

    /** Opens a URI (such as a companion-app deep link) from the IME service. */
    static boolean openUrl(String url) {
        CranposeInputMethodService service = current;
        if (service == null || url == null || url.isEmpty()) {
            return false;
        }
        try {
            Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            service.startActivity(intent);
            return true;
        } catch (Throwable ignored) {
            return false;
        }
    }

    /**
     * Plays haptic feedback of {@code kind} (see {@link CranposeHapticFeedback})
     * on the board's view, which needs no vibrate permission and follows the
     * system's touch feedback setting. Rust calls it from any thread; a call
     * from another thread plays on the main thread a moment later.
     */
    static void haptic(int kind) {
        CranposeInputMethodService service = current;
        if (service == null) {
            return;
        }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            service.playHaptic(kind);
        } else {
            service.handler.post(() -> service.playHaptic(kind));
        }
    }

    private void playHaptic(int kind) {
        if (surfaceView != null) {
            surfaceView.performHapticFeedback(CranposeHapticFeedback.constant(kind));
        }
    }

    private static InputConnection connection() {
        CranposeInputMethodService service = current;
        return service == null ? null : service.getCurrentInputConnection();
    }
}
