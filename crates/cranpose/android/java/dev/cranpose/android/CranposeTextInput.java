package dev.cranpose.android;

import android.annotation.TargetApi;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.Matrix;
import android.graphics.Rect;
import android.os.Build;
import android.text.Editable;
import android.text.Selection;
import android.text.SpannableStringBuilder;
import android.util.Log;
import android.view.ActionMode;
import android.view.KeyEvent;
import android.view.Menu;
import android.view.MenuItem;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.view.autofill.AutofillManager;
import android.view.autofill.AutofillValue;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.CursorAnchorInfo;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;

import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.List;

/**
 * Invisible editor view giving cranpose text fields a real {@link InputConnection}.
 *
 * <p>A {@code NativeActivity} has no Java view overriding
 * {@code onCreateInputConnection}, so IMEs fall back to raw key events and
 * features that need a real editor - autocorrect/suggestions, swipe typing,
 * voice input and composing scripts such as CJK - do not work. This helper
 * attaches a focusable 1x1 view to the activity content view whenever a
 * cranpose text field gains focus; its {@link InputConnection} forwards
 * editing operations (commit, compose, delete-surrounding, key events,
 * editor actions) through JNI into the native text pipeline.
 *
 * <p>A field with an autofill hint makes the view autofillable: {@link #place}
 * moves it over the field, so the autofill service anchors its suggestions
 * there, and a fill reaches the native side as an edit of the whole text.
 *
 * <p>The Java side keeps an {@link Editable} mirror of the field so the IME's
 * synchronous text queries ({@code getTextBeforeCursor} and friends, served
 * by {@link BaseInputConnection}) never have to block on the native thread.
 * The native side owns the truth: it pushes state back via
 * {@link #updateState} after applying the forwarded operations, restarting
 * the input session whenever the two sides diverge (for example when the app
 * rejects or transforms input).
 *
 * <p>All methods are called from native code; view and IME operations are
 * posted to the UI thread. Include this source (and the {@code cranpose}
 * native library) in the Android app build - see
 * {@code cranpose/android/java}.
 */
public final class CranposeTextInput {
    private static final String TAG = "CranposeTextInput";

    private static final int TEXT_ACTION_CUT = 1;
    private static final int TEXT_ACTION_COPY = 2;
    private static final int TEXT_ACTION_PASTE = 3;
    private static final int TEXT_ACTION_SELECT_ALL = 4;
    private static final int ACTION_PROCESS_TEXT_BASE = 100;
    private static final int REQUEST_PROCESS_TEXT = 0x0C9A0000 + 0x500;

    private static volatile SessionState current;

    private CranposeTextInput() {
    }

    /**
     * Opens (or refreshes) the text-input session: attaches the editor view,
     * seeds the {@link Editable} mirror, focuses the view and asks the IME to
     * show. Selection offsets are UTF-16 code units into {@code text}.
     *
     * <p>{@code queueHandle} transfers ownership of one native queue
     * reference to this class; it is released when the session is hidden (or
     * immediately when a session already owns a handle). {@code autofillHint}
     * is the field's {@code View.AUTOFILL_HINT_*} value, or null.
     */
    public static int show(
            Activity activity,
            long queueHandle,
            String text,
            int selStart,
            int selEnd,
            int inputType,
            int imeOptions,
            String autofillHint
    ) {
        try {
            activity.runOnUiThread(() -> {
                SessionState state = current;
                if (state == null) {
                    state = new SessionState(queueHandle);
                    state.editable = new SpannableStringBuilder(text);
                    state.inputType = inputType;
                    state.imeOptions = imeOptions;
                    state.autofillHint = autofillHint;
                    EditorView view = new EditorView(activity, state);
                    state.view = view;
                    setSelectionClamped(state.editable, selStart, selEnd);

                    ViewGroup content = activity.findViewById(android.R.id.content);
                    if (content == null) {
                        Log.w(TAG, "Activity has no content view; cannot install IME editor");
                        state.release();
                        return;
                    }
                    content.addView(view, new ViewGroup.LayoutParams(1, 1));
                    attachKeyboardListener(state, content);
                    current = state;
                } else {
                    // The session already owns a queue handle; drop the new one.
                    nativeImeReleaseQueue(queueHandle);
                    // The same view now stands for another field.
                    dismissActionMode(state);
                    exitAutofill(activity, state);
                    state.inputType = inputType;
                    state.imeOptions = imeOptions;
                    state.autofillHint = autofillHint;
                    state.hasCursorAnchor = false;
                    state.cursorUpdateMonitor = false;
                    state.cursorUpdatePendingImmediate = false;
                    state.editable.replace(0, state.editable.length(), text);
                    BaseInputConnection.removeComposingSpans(state.editable);
                    setSelectionClamped(state.editable, selStart, selEnd);
                    InputMethodManager imm = inputMethodManager(activity);
                    if (imm != null) {
                        // Re-seeding always restarts: the previous session's
                        // composition state is no longer meaningful (and the
                        // editor options may have changed).
                        imm.restartInput(state.view);
                    }
                }

                SessionState active = current;
                if (active == null || active.view == null) {
                    return;
                }
                active.view.requestFocus();
                InputMethodManager imm = inputMethodManager(activity);
                if (imm != null) {
                    imm.showSoftInput(active.view, 0);
                }
            });
            return 0;
        } catch (RuntimeException error) {
            Log.w(TAG, "Failed to show cranpose text input", error);
            return -1;
        }
    }

    /** Closes the session: hides the IME, detaches the editor view. */
    public static void hide(Activity activity) {
        try {
            activity.runOnUiThread(() -> {
                SessionState state = current;
                if (state == null) {
                    return;
                }
                current = null;
                dismissActionMode(state);
                exitAutofill(activity, state);
                detachKeyboardListener(state);
                InputMethodManager imm = inputMethodManager(activity);
                if (imm != null && state.view != null) {
                    imm.hideSoftInputFromWindow(state.view.getWindowToken(), 0);
                }
                if (state.view != null && state.view.getParent() instanceof ViewGroup) {
                    ((ViewGroup) state.view.getParent()).removeView(state.view);
                }
                state.release();
            });
        } catch (RuntimeException error) {
            Log.w(TAG, "Failed to hide cranpose text input", error);
        }
    }

    /**
     * Moves the editor view over the focused field, in physical pixels of the
     * window's frame. The first placement after {@link #show} makes the view
     * autofillable when its field has a hint.
     */
    public static void place(Activity activity, int left, int top, int width, int height) {
        try {
            activity.runOnUiThread(() -> {
                SessionState state = current;
                if (state == null || state.disposed || state.view == null) {
                    return;
                }
                View view = state.view;
                // A status bar or a caption stands above the parent in some windows.
                int[] parent = new int[2];
                if (view.getParent() instanceof View) {
                    ((View) view.getParent()).getLocationInWindow(parent);
                }
                int x = left - parent[0];
                int y = top - parent[1];
                ViewGroup.LayoutParams params = view.getLayoutParams();
                params.width = Math.max(1, width);
                params.height = Math.max(1, height);
                if (params instanceof ViewGroup.MarginLayoutParams) {
                    ((ViewGroup.MarginLayoutParams) params).leftMargin = x;
                    ((ViewGroup.MarginLayoutParams) params).topMargin = y;
                }
                view.setLayoutParams(params);
                // Lay the view out now, so autofill reads the new bounds.
                view.layout(x, y, x + params.width, y + params.height);
                enterAutofill(activity, state);
            });
        } catch (RuntimeException error) {
            Log.w(TAG, "Failed to place cranpose text input", error);
        }
    }

    /**
     * Caches the live caret insertion marker (in window-frame physical pixels)
     * and composing span (in UTF-16 offsets), dispatching {@link CursorAnchorInfo}
     * to the IME whenever {@link InputConnection#requestCursorUpdates} enabled
     * immediate or monitor updates.
     */
    public static void updateCursorAnchor(
            Activity activity,
            float insertionX,
            float insertionTop,
            float insertionBaseline,
            float insertionBottom,
            int compStart,
            int compEnd
    ) {
        try {
            activity.runOnUiThread(() -> {
                SessionState state = current;
                if (state == null || state.disposed || state.view == null) {
                    return;
                }
                state.hasCursorAnchor = true;
                state.insertionX = insertionX;
                state.insertionTop = insertionTop;
                state.insertionBaseline = insertionBaseline;
                state.insertionBottom = insertionBottom;
                state.cursorCompStart = compStart;
                state.cursorCompEnd = compEnd;
                if (state.cursorUpdateMonitor || state.cursorUpdatePendingImmediate) {
                    state.cursorUpdatePendingImmediate = false;
                    dispatchCursorAnchorInfo(activity, state);
                }
            });
        } catch (RuntimeException error) {
            Log.w(TAG, "Failed to update cursor anchor info", error);
        }
    }

    private static void dispatchCursorAnchorInfo(Context context, SessionState state) {
        if (state.disposed || state.view == null || !state.hasCursorAnchor) {
            return;
        }
        InputMethodManager imm = inputMethodManager(context);
        if (imm == null) {
            return;
        }
        int[] windowOrigin = new int[2];
        state.view.getRootView().getLocationOnScreen(windowOrigin);
        Matrix matrix = new Matrix();
        matrix.setTranslate(windowOrigin[0], windowOrigin[1]);

        CursorAnchorInfo.Builder builder = state.cursorAnchorBuilder;
        builder.reset();
        builder.setMatrix(matrix);

        int selStart = Math.max(0, Selection.getSelectionStart(state.editable));
        int selEnd = Math.max(0, Selection.getSelectionEnd(state.editable));
        builder.setSelectionRange(selStart, selEnd);

        int length = state.editable.length();
        if (state.cursorCompStart >= 0
                && state.cursorCompEnd > state.cursorCompStart
                && state.cursorCompEnd <= length) {
            builder.setComposingText(
                    state.cursorCompStart,
                    state.editable.subSequence(state.cursorCompStart, state.cursorCompEnd)
            );
        }
        builder.setInsertionMarkerLocation(
                state.insertionX,
                state.insertionTop,
                state.insertionBaseline,
                state.insertionBottom,
                CursorAnchorInfo.FLAG_HAS_VISIBLE_REGION
        );
        imm.updateCursorAnchorInfo(state.view, builder.build());
    }

    /**
     * Shows a native Android floating {@link ActionMode} menu anchored to
     * {@code [left, top, width, height]} in window-frame physical pixels,
     * populated with standard Cut/Copy/Paste/Select All actions and any
     * matching {@link Intent#ACTION_PROCESS_TEXT} helpers when non-secure text
     * is selected.
     */
    public static void showTextActionMenu(
            Activity activity,
            int left,
            int top,
            int width,
            int height,
            boolean canCut,
            boolean canCopy,
            boolean canPaste,
            boolean canSelectAll
    ) {
        try {
            activity.runOnUiThread(() -> {
                SessionState state = current;
                if (state == null || state.disposed || state.view == null) {
                    return;
                }
                dismissActionMode(state);
                FloatingMenu menu = new FloatingMenu(
                        activity, state, new Rect(left, top, left + width, top + height));
                menu.canCut = canCut;
                menu.canCopy = canCopy;
                menu.canPaste = canPaste;
                menu.canSelectAll = canSelectAll;
                if (canCopy) {
                    menu.takeTextHelpers();
                }
                state.actionMode = state.view.startActionMode(menu, ActionMode.TYPE_FLOATING);
            });
        } catch (RuntimeException error) {
            Log.w(TAG, "Failed to show the text menu", error);
        }
    }

    /** Dismisses any active native text {@link ActionMode} menu. */
    public static void hideTextActionMenu(Activity activity) {
        try {
            activity.runOnUiThread(() -> dismissActionMode(current));
        } catch (RuntimeException error) {
            Log.w(TAG, "Failed to hide floating text ActionMode", error);
        }
    }

    private static void dismissActionMode(SessionState state) {
        if (state != null && state.actionMode != null) {
            ActionMode mode = state.actionMode;
            state.actionMode = null;
            mode.finish();
        }
    }

    private static AutofillManager autofillManager(Context context) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? context.getSystemService(AutofillManager.class)
                : null;
    }

    private static void enterAutofill(Context context, SessionState state) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O
                || state.autofillEntered || state.autofillHint == null) {
            return;
        }
        AutofillManager autofill = autofillManager(context);
        if (autofill == null) {
            return;
        }
        state.view.setAutofillHints(state.autofillHint);
        state.view.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_YES);
        autofill.notifyViewEntered(state.view);
        state.autofillEntered = true;
    }

    private static void exitAutofill(Context context, SessionState state) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O
                || !state.autofillEntered || state.view == null) {
            return;
        }
        state.autofillEntered = false;
        AutofillManager autofill = autofillManager(context);
        if (autofill != null) {
            autofill.notifyViewExited(state.view);
            state.view.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        }
    }

    /**
     * Pushes the native editor state into the mirror. Selection/composition
     * offsets are UTF-16 code units; composition -1/-1 means none.
     *
     * <p>If the text content already matches, only the selection (and the
     * IME's view of it via {@code updateSelection}) is refreshed - this is
     * the common case after the native side applied a forwarded operation
     * verbatim. A content mismatch means the two sides diverged, so the
     * whole input session is restarted.
     */
    public static void updateState(
            Activity activity,
            String text,
            int selStart,
            int selEnd,
            int compStart,
            int compEnd
    ) {
        try {
            activity.runOnUiThread(() -> {
                SessionState state = current;
                if (state == null || state.disposed || state.view == null) {
                    return;
                }
                boolean textChanged = !contentEquals(state.editable, text);
                if (textChanged) {
                    state.editable.replace(0, state.editable.length(), text);
                    BaseInputConnection.removeComposingSpans(state.editable);
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && state.autofillEntered) {
                        AutofillManager autofill = autofillManager(activity);
                        if (autofill != null) {
                            autofill.notifyValueChanged(state.view);
                        }
                    }
                }
                setSelectionClamped(state.editable, selStart, selEnd);
                InputMethodManager imm = inputMethodManager(activity);
                if (imm == null) {
                    return;
                }
                if (textChanged) {
                    imm.restartInput(state.view);
                } else {
                    int length = state.editable.length();
                    int candStart = compStart >= 0 ? Math.min(compStart, length) : -1;
                    int candEnd = compEnd >= 0 ? Math.min(compEnd, length) : -1;
                    imm.updateSelection(
                            state.view,
                            Selection.getSelectionStart(state.editable),
                            Selection.getSelectionEnd(state.editable),
                            candStart,
                            candEnd
                    );
                    state.cursorCompStart = candStart;
                    state.cursorCompEnd = candEnd;
                    if (state.cursorUpdateMonitor && state.hasCursorAnchor) {
                        dispatchCursorAnchorInfo(activity, state);
                    }
                }
            });
        } catch (RuntimeException error) {
            Log.w(TAG, "Failed to update cranpose text input state", error);
        }
    }

    private static InputMethodManager inputMethodManager(Context context) {
        return (InputMethodManager) context.getSystemService(Context.INPUT_METHOD_SERVICE);
    }

    private static boolean contentEquals(Editable editable, String text) {
        int length = editable.length();
        if (length != text.length()) {
            return false;
        }
        for (int i = 0; i < length; i++) {
            if (editable.charAt(i) != text.charAt(i)) {
                return false;
            }
        }
        return true;
    }

    private static void setSelectionClamped(Editable editable, int start, int end) {
        int length = editable.length();
        int clampedStart = Math.max(0, Math.min(start, length));
        int clampedEnd = Math.max(0, Math.min(end, length));
        Selection.setSelection(editable, clampedStart, clampedEnd);
    }

    private static int utf8Length(CharSequence text) {
        return text.toString().getBytes(StandardCharsets.UTF_8).length;
    }

    /**
     * The system's floating menu over the selection of the focused field: the
     * actions the field offers, then the apps that work on selected text, such
     * as a translator.
     */
    private static final class FloatingMenu extends ActionMode.Callback2 {
        private final Activity activity;
        private final SessionState state;
        private final Rect selection;
        private boolean canCut;
        private boolean canCopy;
        private boolean canPaste;
        private boolean canSelectAll;
        private String selectedText = "";
        private List<ResolveInfo> textHelpers = Collections.emptyList();

        FloatingMenu(Activity activity, SessionState state, Rect selection) {
            this.activity = activity;
            this.state = state;
            this.selection = selection;
        }

        void takeTextHelpers() {
            int length = state.editable.length();
            int start = Math.min(Math.max(0, Selection.getSelectionStart(state.editable)), length);
            int end = Math.min(Math.max(0, Selection.getSelectionEnd(state.editable)), length);
            if (start == end) {
                return;
            }
            selectedText = state.editable
                    .subSequence(Math.min(start, end), Math.max(start, end))
                    .toString();
            textHelpers = activity.getPackageManager().queryIntentActivities(
                    new Intent(Intent.ACTION_PROCESS_TEXT).setType("text/plain"), 0);
        }

        @Override
        public boolean onCreateActionMode(ActionMode mode, Menu menu) {
            add(menu, canCut, TEXT_ACTION_CUT, android.R.string.cut);
            add(menu, canCopy, TEXT_ACTION_COPY, android.R.string.copy);
            add(menu, canPaste, TEXT_ACTION_PASTE, android.R.string.paste);
            add(menu, canSelectAll, TEXT_ACTION_SELECT_ALL, android.R.string.selectAll);
            PackageManager packages = activity.getPackageManager();
            for (int index = 0; index < textHelpers.size(); index++) {
                int id = ACTION_PROCESS_TEXT_BASE + index;
                menu.add(Menu.NONE, id, id, textHelpers.get(index).loadLabel(packages))
                        .setShowAsAction(MenuItem.SHOW_AS_ACTION_NEVER);
            }
            return menu.size() > 0;
        }

        private static void add(Menu menu, boolean offered, int action, int label) {
            if (offered) {
                menu.add(Menu.NONE, action, action, label)
                        .setShowAsAction(MenuItem.SHOW_AS_ACTION_IF_ROOM);
            }
        }

        @Override
        public boolean onPrepareActionMode(ActionMode mode, Menu menu) {
            return false;
        }

        @Override
        public boolean onActionItemClicked(ActionMode mode, MenuItem item) {
            int id = item.getItemId();
            if (id < ACTION_PROCESS_TEXT_BASE) {
                if (!state.disposed) {
                    nativeImeTextAction(state.queueHandle, id);
                }
            } else {
                openTextHelper(textHelpers.get(id - ACTION_PROCESS_TEXT_BASE));
            }
            mode.finish();
            return true;
        }

        /** Hands the selected text to another app, whose answer takes the text's place. */
        private void openTextHelper(ResolveInfo helper) {
            Intent intent = new Intent(Intent.ACTION_PROCESS_TEXT)
                    .setClassName(helper.activityInfo.packageName, helper.activityInfo.name)
                    .setType("text/plain")
                    .putExtra(Intent.EXTRA_PROCESS_TEXT, selectedText)
                    .putExtra(Intent.EXTRA_PROCESS_TEXT_READONLY, !canCut);
            try {
                if (canCut && activity instanceof CranposeActivity) {
                    CranposeActivity.registerActivityResultHandler(
                            REQUEST_PROCESS_TEXT, this::takeHelpersAnswer);
                    activity.startActivityForResult(intent, REQUEST_PROCESS_TEXT);
                } else {
                    activity.startActivity(intent);
                }
            } catch (RuntimeException error) {
                Log.w(TAG, "Failed to open an app for the selected text", error);
            }
        }

        private void takeHelpersAnswer(Activity owner, int resultCode, Intent data) {
            CranposeActivity.registerActivityResultHandler(REQUEST_PROCESS_TEXT, null);
            CharSequence answer = resultCode == Activity.RESULT_OK && data != null
                    ? data.getCharSequenceExtra(Intent.EXTRA_PROCESS_TEXT)
                    : null;
            if (answer == null || state.disposed || state.view == null) {
                return;
            }
            new Connection(state.view, state).commitText(answer, 1);
            InputMethodManager imm = inputMethodManager(owner);
            if (imm != null) {
                imm.restartInput(state.view);
            }
        }

        @Override
        public void onGetContentRect(ActionMode mode, View view, Rect outRect) {
            int[] origin = new int[2];
            view.getLocationInWindow(origin);
            outRect.set(selection);
            outRect.offset(-origin[0], -origin[1]);
        }

        @Override
        public void onDestroyActionMode(ActionMode mode) {
            if (state.actionMode == mode) {
                state.actionMode = null;
            }
        }
    }

    /** Session state shared between the editor view and its InputConnection. */
    private static final class SessionState {
        final long queueHandle;
        volatile View view;
        volatile boolean disposed;
        /** {@link EditorInfo#inputType} and the action part of
         * {@link EditorInfo#imeOptions}, worked out natively from the field's
         * keyboard options. */
        volatile int inputType;
        volatile int imeOptions;
        /** The field's autofill hint, or null when autofill leaves it alone. */
        volatile String autofillHint;
        /** Whether autofill was told the view stands for the field. */
        boolean autofillEntered;
        Editable editable;
        /** Content view the keyboard-height listener is attached to. */
        View insetsView;
        ViewTreeObserver.OnGlobalLayoutListener keyboardListener;
        int lastKeyboardHeightPx = -1;
        boolean hasCursorAnchor;
        boolean cursorUpdateMonitor;
        boolean cursorUpdatePendingImmediate;
        float insertionX;
        float insertionTop;
        float insertionBaseline;
        float insertionBottom;
        int cursorCompStart = -1;
        int cursorCompEnd = -1;
        final CursorAnchorInfo.Builder cursorAnchorBuilder =
                new CursorAnchorInfo.Builder();
        ActionMode actionMode;

        SessionState(long queueHandle) {
            this.queueHandle = queueHandle;
        }

        void release() {
            if (!disposed) {
                disposed = true;
                view = null;
                actionMode = null;
                nativeImeReleaseQueue(queueHandle);
            }
        }
    }

    /**
     * Attaches a global-layout listener that reports the on-screen keyboard's
     * height (physical px, 0 when hidden) via {@link #nativeImeInsetsChanged}.
     *
     * <p>Uses the visible-display-frame heuristic (the portion of the window not
     * covered by the keyboard), which works on every supported API level — the
     * {@code WindowInsets.Type.ime()} API only exists on API 30+. The reported
     * height is the distance from the visible frame's bottom to the window
     * bottom, i.e. how much the keyboard covers; small values (system bars with
     * no keyboard) are treated as hidden.
     */
    private static void attachKeyboardListener(SessionState state, final ViewGroup content) {
        final View root = content.getRootView();
        ViewTreeObserver.OnGlobalLayoutListener listener = () -> {
            if (state.disposed) {
                return;
            }
            Rect frame = new Rect();
            root.getWindowVisibleDisplayFrame(frame);
            int windowHeight = root.getHeight();
            // The visible frame counts from the top of the display, and a
            // window below a status bar or in a split screen does not start
            // there.
            int[] windowOrigin = new int[2];
            root.getLocationOnScreen(windowOrigin);
            int covered = windowOrigin[1] + windowHeight - frame.bottom;
            // Ignore small margins (navigation bar / rounding) that are not the
            // keyboard, so a hidden keyboard reports zero.
            int keyboardHeight = covered > windowHeight / 6 ? covered : 0;
            if (keyboardHeight != state.lastKeyboardHeightPx) {
                state.lastKeyboardHeightPx = keyboardHeight;
                nativeImeInsetsChanged(state.queueHandle, keyboardHeight);
            }
        };
        root.getViewTreeObserver().addOnGlobalLayoutListener(listener);
        state.insetsView = root;
        state.keyboardListener = listener;
    }

    private static void detachKeyboardListener(SessionState state) {
        if (state.insetsView != null && state.keyboardListener != null) {
            state.insetsView.getViewTreeObserver()
                    .removeOnGlobalLayoutListener(state.keyboardListener);
        }
        if (state.lastKeyboardHeightPx != 0 && !state.disposed) {
            nativeImeInsetsChanged(state.queueHandle, 0);
        }
        state.insetsView = null;
        state.keyboardListener = null;
    }

    /** Invisible focusable view whose InputConnection feeds the native pipeline. */
    private static final class EditorView extends View {
        private final SessionState state;

        EditorView(Context context, SessionState state) {
            super(context);
            this.state = state;
            setFocusable(true);
            setFocusableInTouchMode(true);
            // Autofillable only once placed over its field (see place).
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                setImportantForAutofill(IMPORTANT_FOR_AUTOFILL_NO);
            }
            // The field's own node in the semantics tree describes it.
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        /**
         * No rectangle, so that Android does not pan the window to the view.
         * The app scrolls its field above the keyboard itself. A pan moves the
         * touches and not the native surface: a finger would then act far from
         * the place it touches.
         */
        @Override
        public void getFocusedRect(Rect rect) {
            rect.setEmpty();
        }

        @TargetApi(Build.VERSION_CODES.O)
        @Override
        public int getAutofillType() {
            return state.autofillHint != null ? AUTOFILL_TYPE_TEXT : AUTOFILL_TYPE_NONE;
        }

        @TargetApi(Build.VERSION_CODES.O)
        @Override
        public AutofillValue getAutofillValue() {
            return state.autofillHint != null
                    ? AutofillValue.forText(state.editable.toString())
                    : null;
        }

        /** Replaces the field's text through the same queue as the IME. */
        @TargetApi(Build.VERSION_CODES.O)
        @Override
        public void autofill(AutofillValue value) {
            if (state.disposed || state.autofillHint == null || value == null
                    || !value.isText()) {
                return;
            }
            Connection connection = new Connection(this, state);
            connection.finishComposingText();
            connection.setSelection(0, state.editable.length());
            connection.commitText(value.getTextValue(), 1);
            InputMethodManager imm = inputMethodManager(getContext());
            if (imm != null) {
                imm.restartInput(this);
            }
        }

        @Override
        public boolean onCheckIsTextEditor() {
            return true;
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
            if (state.disposed) {
                return null;
            }
            state.cursorUpdateMonitor = false;
            state.cursorUpdatePendingImmediate = false;
            outAttrs.inputType = state.inputType;
            // NO_EXTRACT_UI/NO_FULLSCREEN: the fullscreen extract editor would
            // hide the composed UI entirely.
            outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN
                    | EditorInfo.IME_FLAG_NO_EXTRACT_UI
                    | state.imeOptions;
            outAttrs.initialSelStart = Selection.getSelectionStart(state.editable);
            outAttrs.initialSelEnd = Selection.getSelectionEnd(state.editable);
            return new Connection(this, state);
        }
    }

    /**
     * Forwards IME editing operations to native code while keeping the local
     * {@link Editable} mirror in sync via {@link BaseInputConnection}'s
     * full-editor implementation (which also serves all text queries).
     */
    private static final class Connection extends BaseInputConnection {
        private final SessionState state;

        Connection(View view, SessionState state) {
            super(view, true);
            this.state = state;
        }

        @Override
        public Editable getEditable() {
            return state.editable;
        }

        @Override
        public boolean requestCursorUpdates(int cursorUpdateMode) {
            if (state.disposed) {
                return false;
            }
            boolean immediate = (cursorUpdateMode & InputConnection.CURSOR_UPDATE_IMMEDIATE) != 0;
            boolean monitor = (cursorUpdateMode & InputConnection.CURSOR_UPDATE_MONITOR) != 0;
            state.cursorUpdateMonitor = monitor;
            if (immediate) {
                if (state.hasCursorAnchor) {
                    if (state.view != null) {
                        dispatchCursorAnchorInfo(state.view.getContext(), state);
                    }
                } else {
                    state.cursorUpdatePendingImmediate = true;
                }
            }
            return true;
        }

        @Override
        public boolean commitText(CharSequence text, int newCursorPosition) {
            if (!state.disposed) {
                nativeImeCommitText(state.queueHandle, text.toString(), newCursorPosition);
            }
            return super.commitText(text, newCursorPosition);
        }

        @Override
        public boolean setComposingText(CharSequence text, int newCursorPosition) {
            if (!state.disposed) {
                nativeImeSetComposingText(state.queueHandle, text.toString(), newCursorPosition);
            }
            return super.setComposingText(text, newCursorPosition);
        }

        @Override
        public boolean setComposingRegion(int start, int end) {
            if (!state.disposed) {
                Editable editable = getEditable();
                int length = editable.length();
                int clampedStart = Math.max(0, Math.min(Math.min(start, end), length));
                int clampedEnd = Math.max(0, Math.min(Math.max(start, end), length));
                int startBytes = utf8Length(editable.subSequence(0, clampedStart));
                int endBytes =
                        startBytes + utf8Length(editable.subSequence(clampedStart, clampedEnd));
                nativeImeSetComposingRegion(state.queueHandle, startBytes, endBytes);
            }
            return super.setComposingRegion(start, end);
        }

        @Override
        public boolean setSelection(int start, int end) {
            if (!state.disposed) {
                // Move the caret/selection natively (BaseInputConnection's
                // default only touches the local Editable mirror). This is how
                // Gboard's spacebar-swipe scrubs the cursor.
                Editable editable = getEditable();
                int length = editable.length();
                int clampedStart = Math.max(0, Math.min(Math.min(start, end), length));
                int clampedEnd = Math.max(0, Math.min(Math.max(start, end), length));
                int startBytes = utf8Length(editable.subSequence(0, clampedStart));
                int endBytes =
                        startBytes + utf8Length(editable.subSequence(clampedStart, clampedEnd));
                nativeImeSetSelection(state.queueHandle, startBytes, endBytes);
            }
            return super.setSelection(start, end);
        }

        @Override
        public boolean finishComposingText() {
            if (!state.disposed) {
                nativeImeFinishComposing(state.queueHandle);
            }
            return super.finishComposingText();
        }

        @Override
        public boolean deleteSurroundingText(int beforeLength, int afterLength) {
            if (!state.disposed) {
                // Convert the UTF-16 char counts into UTF-8 byte counts using
                // the mirror (the native side counts bytes).
                Editable editable = getEditable();
                int selStart = Selection.getSelectionStart(editable);
                int selEnd = Selection.getSelectionEnd(editable);
                if (selStart >= 0 && selEnd >= 0) {
                    int start = Math.min(selStart, selEnd);
                    int end = Math.max(selStart, selEnd);
                    int beforeChars = Math.max(0, Math.min(beforeLength, start));
                    int afterChars = Math.max(0, Math.min(afterLength, editable.length() - end));
                    int beforeBytes = utf8Length(editable.subSequence(start - beforeChars, start));
                    int afterBytes = utf8Length(editable.subSequence(end, end + afterChars));
                    nativeImeDeleteSurrounding(state.queueHandle, beforeBytes, afterBytes);
                }
            }
            return super.deleteSurroundingText(beforeLength, afterLength);
        }

        @Override
        public boolean deleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
            if (beforeLength < 0 || afterLength < 0) {
                return false;
            }
            if (!state.disposed) {
                nativeImeDeleteSurroundingCodePoints(state.queueHandle, beforeLength, afterLength);
            }
            return super.deleteSurroundingTextInCodePoints(beforeLength, afterLength);
        }

        @Override
        public boolean sendKeyEvent(KeyEvent event) {
            if (state.disposed) {
                return false;
            }
            // Forward through the IME queue instead of super (which would
            // inject into the window input queue and double-deliver through
            // the native key path).
            nativeImeSendKeyEvent(
                    state.queueHandle,
                    event.getAction(),
                    event.getKeyCode(),
                    event.getMetaState(),
                    event.getUnicodeChar()
            );
            // Mirror the common editing keys BaseInputConnection would have
            // delivered so the Editable stays in sync until the next native
            // state push.
            if (event.getAction() == KeyEvent.ACTION_DOWN
                    && event.getKeyCode() == KeyEvent.KEYCODE_DEL) {
                Editable editable = getEditable();
                int selStart = Selection.getSelectionStart(editable);
                int selEnd = Selection.getSelectionEnd(editable);
                if (selStart >= 0 && selEnd >= 0) {
                    int start = Math.min(selStart, selEnd);
                    int end = Math.max(selStart, selEnd);
                    if (start != end) {
                        editable.delete(start, end);
                    } else if (start > 0) {
                        int deleteFrom = start - 1;
                        // Keep surrogate pairs intact.
                        if (deleteFrom > 0
                                && Character.isLowSurrogate(editable.charAt(deleteFrom))
                                && Character.isHighSurrogate(editable.charAt(deleteFrom - 1))) {
                            deleteFrom -= 1;
                        }
                        editable.delete(deleteFrom, start);
                    }
                }
            }
            return true;
        }

        @Override
        public boolean performEditorAction(int actionCode) {
            if (!state.disposed) {
                nativeImePerformEditorAction(state.queueHandle, actionCode);
            }
            return true;
        }
    }

    private static native void nativeImeCommitText(
            long queueHandle, String text, int newCursorPosition);

    private static native void nativeImeSetComposingText(
            long queueHandle, String text, int newCursorPosition);

    private static native void nativeImeSetComposingRegion(
            long queueHandle, int startBytes, int endBytes);

    private static native void nativeImeSetSelection(
            long queueHandle, int startBytes, int endBytes);

    private static native void nativeImeFinishComposing(long queueHandle);

    private static native void nativeImeDeleteSurrounding(
            long queueHandle, int beforeBytes, int afterBytes);

    private static native void nativeImeDeleteSurroundingCodePoints(
            long queueHandle, int beforeCodePoints, int afterCodePoints);

    private static native void nativeImeSendKeyEvent(
            long queueHandle, int action, int keyCode, int metaState, int unicodeChar);

    private static native void nativeImePerformEditorAction(long queueHandle, int actionCode);

    private static native void nativeImeTextAction(long queueHandle, int actionCode);

    private static native void nativeImeInsetsChanged(long queueHandle, int bottomPx);

    private static native void nativeImeReleaseQueue(long queueHandle);
}
