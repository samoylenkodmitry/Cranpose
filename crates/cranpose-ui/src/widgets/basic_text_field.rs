//! BasicTextField widget for editable text input.
//!
//! This module provides the `BasicTextField` composable following Jetpack Compose's
//! `BasicTextField` pattern from `compose/foundation/foundation/src/commonMain/kotlin/androidx/compose/foundation/text/BasicTextField.kt`.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use cranpose_core::{MutableState, NodeId, SideEffect, mutableStateOf, remember};
use cranpose_foundation::{
    modifier_element,
    text::{
        InputTransformation, OutputTransformation, TextFieldLineLimits, TextFieldState, TextRange,
    },
};
use cranpose_ui_graphics::{Color, Point, ProjectiveTransform, Rect};

use crate::{
    bring_into_view::local_bring_into_view_responder,
    clipboard_session::{clipboard_can_paste, clipboard_paste_into_focus, clipboard_write_text},
    composable,
    keyboard_options::{KeyboardActionHandler, KeyboardOptions},
    layout::{
        core::Alignment,
        policies::{BoxMeasurePolicy, EmptyMeasurePolicy},
    },
    modifier::Modifier,
    safe_area::local_ime_insets,
    text::{AnnotatedString, TextStyle},
    text_field_decorator_node::TextFieldDecoratorElement,
    text_field_focus::{dispatch_copy, dispatch_cut, dispatch_select_all},
    text_field_handle_controller::{TextFieldHandleController, TextFieldHandleMetrics},
    text_field_modifier_node::{TextFieldElement, TextFieldRefs},
    text_selection::{
        HANDLE_RADIUS, HandleGrabOffset, HandleKind, LineAffinity, selection_after_handle_drag,
    },
    widgets::{
        CaretActionMenu, Layout, LoupeTarget, MenuAnchor, SelectionHandle, SelectionLoupe,
        TextSelectionMenu, loupe_target_for_drag,
    },
};

/// Hold duration before a stationary touch press on the text claims the
/// gesture (word-select + menu while the finger is still down).
const TEXT_LONG_PRESS_MS: u64 = 500;
/// Travel beyond this (dp) before the hold elapses is a drag, not a
/// long-press.
const TEXT_LONG_PRESS_SLOP: f32 = 12.0;

/// Frame-clock watcher for the long-press → slide-to-menu gesture: armed by
/// the composition when the field node publishes a fresh touch press, it
/// claims the gesture after the hold threshold (selecting the word under
/// the press; the range-change side effect opens the menu). The composition
/// slot holds the only strong reference — dropping it (press ended, field
/// recomposed away) cancels the pending frame callback.
struct LongPressWatcher {
    controller: TextFieldHandleController,
    state: TextFieldState,
    style: TextStyle,
    start: Point,
    start_nanos: Cell<Option<u64>>,
    registration: RefCell<Option<cranpose_core::internal::FrameCallbackRegistration>>,
    frame_clock: cranpose_core::internal::FrameClock,
}

impl LongPressWatcher {
    fn arm(self: &Rc<Self>) {
        let weak: Weak<Self> = Rc::downgrade(self);
        let registration = self.frame_clock.with_frame_nanos(move |now| {
            let Some(watcher) = weak.upgrade() else {
                return;
            };
            watcher.tick(now);
        });
        *self.registration.borrow_mut() = Some(registration);
        crate::request_render_invalidation();
    }

    fn tick(self: Rc<Self>, now: u64) {
        self.registration.borrow_mut().take();
        let Some(press) = self.controller.press() else {
            return;
        };
        let moved = (press.position.x - self.start.x)
            .abs()
            .max((press.position.y - self.start.y).abs());
        if (press.start.x - self.start.x).abs() > 0.5
            || (press.start.y - self.start.y).abs() > 0.5
            || moved > TEXT_LONG_PRESS_SLOP
        {
            return;
        }
        let start = match self.start_nanos.get() {
            Some(value) => value,
            None => {
                self.start_nanos.set(Some(now));
                now
            }
        };
        if now.saturating_sub(start) < TEXT_LONG_PRESS_MS * 1_000_000 {
            self.arm();
            return;
        }
        self.controller.claim_gesture();
        let Some(metrics) = self.controller.metrics() else {
            return;
        };
        let presentation = self.controller.presentation(self.state);
        let offset = presentation.to_source(window_pos_to_offset(
            presentation.text(),
            &self.style,
            &metrics,
            self.start,
            0.0,
        ));
        let (word_start, word_end) = self
            .state
            .with_text(|text| crate::word_boundaries::find_word_boundaries(text, offset));
        self.state.edit(|buffer| {
            buffer.select(TextRange::new(word_start, word_end));
        });
        crate::request_render_invalidation();
    }
}

/// Local position where a handle's tip should sit for the caret/selection
/// endpoint at byte `offset`: the bottom of that offset's visual line.
/// `affinity` decides the line at a shared soft-wrap boundary: selection ENDS,
/// the cursor handle and the loupe anchor upstream (the line the finger rides),
/// the selection START anchors downstream (the first highlighted glyph).
fn handle_tip_local_pos(
    text: &str,
    style: &TextStyle,
    metrics: &TextFieldHandleMetrics,
    offset: usize,
    affinity: LineAffinity,
) -> Point {
    let offset = offset.min(text.len());
    let (line_index, line_start) = crate::text_field_modifier_node::caret_visual_line_for_offset(
        text,
        style,
        metrics.wrap_width,
        offset,
        affinity,
    );
    let caret_x = crate::text::get_cursor_x_for_offset(
        &AnnotatedString::from(&text[line_start..offset]),
        style,
        offset - line_start,
    );
    Point {
        x: metrics.padding_left + caret_x - metrics.scroll_offset,
        y: metrics.padding_top
            + line_index as f32 * metrics.line_height
            + metrics.glyph_box.0
            + metrics.glyph_box.1,
    }
}

// Where a caret sits: the tip of its handle, at the bottom of its line, in
// the field's coordinates and in the window, and the caret's window rect.
struct CaretPlace {
    local: Point,
    tip: Point,
    rect: Rect,
}

fn caret_window_geometry(
    text: &str,
    style: &TextStyle,
    metrics: &TextFieldHandleMetrics,
    offset: usize,
    affinity: LineAffinity,
) -> CaretPlace {
    let local = handle_tip_local_pos(text, style, metrics, offset, affinity);
    let rect = metrics.local_to_window.bounds_for_rect(Rect {
        x: local.x,
        y: local.y - metrics.glyph_box.1,
        width: 2.0,
        height: metrics.glyph_box.1,
    });
    CaretPlace {
        local,
        tip: metrics.local_to_window.map_point(local),
        rect,
    }
}

// Maps the field's coordinates to the window where the scene places the
// field now; `placed` until the scene placed it.
fn field_to_window(
    controller: &TextFieldHandleController,
    placed: ProjectiveTransform,
) -> impl Fn() -> ProjectiveTransform + 'static {
    let controller = controller.clone();
    move || controller.local_to_window_now().unwrap_or(placed)
}

/// Maps a window-space drag position back to the nearest text byte offset in
/// the field. `y_bias` is the finger-to-line offset captured when the handle
/// was grabbed (`grab line bottom − finger y`): adding it back keeps the drag
/// targeting the line the finger means, whether the grab was on the line
/// itself (stem/edge) or on the dot hanging outside it — the reference drags
/// preserve the initial finger-to-line relationship.
fn window_pos_to_offset(
    text: &str,
    style: &TextStyle,
    metrics: &TextFieldHandleMetrics,
    window_pos: Point,
    y_bias: f32,
) -> usize {
    let Some(inverse) = metrics.local_to_window.inverse() else {
        return 0;
    };
    let local = inverse.map_point(Point {
        y: window_pos.y + y_bias,
        ..window_pos
    });
    let local_x = (local.x - metrics.padding_left + metrics.scroll_offset).max(0.0);
    let local_y = (local.y - 0.5 * metrics.line_height - metrics.padding_top).max(0.0);
    crate::text::offset_for_position_wrapped(text, style, metrics.wrap_width, local_x, local_y)
}
/// Edits text through a retained [`TextFieldState`]. `modifier` controls the
/// field bounds and input, and `style` controls the text. Use
/// [`BasicTextFieldWithOptions`] for line limits, cursor color and edit callbacks.
///
/// # Example
///
/// ```rust
/// use cranpose_ui::*;
///
/// #[composable]
/// fn NameField() {
///     let text =
///         cranpose_core::remember(|| TextFieldState::new("Initial text")).with(|state| *state);
///     BasicTextField(text, Modifier::empty().padding(8.0), TextStyle::default());
/// }
/// ```
#[composable]
pub fn BasicTextField(state: TextFieldState, modifier: Modifier, style: TextStyle) -> NodeId {
    BasicTextFieldWithOptions(
        state,
        modifier,
        BasicTextFieldOptions {
            text_style: style,
            ..BasicTextFieldOptions::default()
        },
    )
}

/// Options for customizing BasicTextField appearance and behavior.
#[derive(Debug, Clone, PartialEq)]
pub struct BasicTextFieldOptions {
    /// Text style
    pub text_style: TextStyle,
    /// The caret's color. The selection's highlight and handles take
    /// [`crate::local_text_selection_colors`].
    pub cursor_color: Color,
    /// Line limits: SingleLine or MultiLine with optional min/max
    pub line_limits: TextFieldLineLimits,
    /// Whether gaining focus opens the software keyboard. Defaults to `true`.
    ///
    /// When `false`, programmatic and keyboard-navigation focus leave the
    /// software keyboard hidden. A pointer tap still explicitly opens it.
    /// Changing this to `true` while focused also requests the keyboard.
    /// Changing it to `false` preserves an already visible keyboard.
    pub show_keyboard_on_focus: bool,
    /// The software keyboard the field asks for and its action key.
    pub keyboard_options: KeyboardOptions,
    /// Runs the keyboard's action key, and Enter in a single-line field.
    /// Without it the action's default runs: Next and Previous move focus,
    /// Done hides the software keyboard.
    pub on_keyboard_action: Option<KeyboardActionHandler>,
    /// Changes or rejects each edit the person makes, such as a length
    /// limit or a filter on what can be typed.
    pub input_transformation: Option<InputTransformation>,
    /// Changes how the field shows its text without changing the text.
    /// Make it once, with `remember`: the field lays out again whenever it
    /// gets a different one.
    pub output_transformation: Option<OutputTransformation>,
}

impl Default for BasicTextFieldOptions {
    fn default() -> Self {
        Self {
            text_style: TextStyle::default(),
            cursor_color: Color(0.0, 0.478, 1.0, 1.0),
            line_limits: TextFieldLineLimits::default(),
            show_keyboard_on_focus: true,
            keyboard_options: KeyboardOptions::default(),
            on_keyboard_action: None,
            input_transformation: None,
            output_transformation: None,
        }
    }
}

/// Scope passed to a basic text field decoration box.
///
/// The decoration may place arbitrary composables around the editable content,
/// but must call [`inner_text_field`](Self::inner_text_field) exactly once.
#[derive(Clone)]
pub struct BasicTextFieldDecorationScope {
    inner: Rc<dyn Fn() -> NodeId>,
}

impl BasicTextFieldDecorationScope {
    /// Composes the editable text area and returns its node id. The decoration box must call this
    /// exactly once.
    pub fn inner_text_field(&self) -> NodeId {
        (self.inner)()
    }
}

impl PartialEq for BasicTextFieldDecorationScope {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

/// Creates an editable field and lets `decoration_box` place composable labels,
/// placeholders, icons, buttons, prefixes, or suffixes around it.
///
/// As in Compose, the decoration box is the field: `modifier` applies to it,
/// and it takes the field's pointer input, focus and semantics, so a press
/// anywhere in it edits the text. The inner field only lays out and draws
/// the text, as wide as the text unless the decoration stretches it (a
/// `Box` that propagates its minimum constraints, for one).
#[composable(no_skip)]
pub fn BasicTextFieldDecorated<D>(
    state: TextFieldState,
    modifier: Modifier,
    options: BasicTextFieldOptions,
    decoration_box: D,
) -> NodeId
where
    D: Fn(BasicTextFieldDecorationScope) + 'static,
{
    let refs = remember(TextFieldRefs::new).with(TextFieldRefs::clone);
    let decorator = TextFieldDecoratorElement::new(
        state,
        refs.clone(),
        options.text_style.clone(),
        options.line_limits,
        crate::modal::local_modal_depth().current(),
    );
    let scope = BasicTextFieldDecorationScope {
        inner: Rc::new(move || {
            TextFieldNode(
                state,
                Modifier::empty(),
                options.clone(),
                Some(refs.clone()),
                false,
            )
        }),
    };
    Layout(
        modifier.then(Modifier::from_dyn_element(modifier_element(decorator))),
        BoxMeasurePolicy::new(Alignment::TOP_START, true),
        move || decoration_box(scope.clone()),
    )
}

/// Creates an editable text field with custom options.
///
/// This is the full version of `BasicTextField` with all configuration options.
#[composable]
pub fn BasicTextFieldWithOptions(
    state: TextFieldState,
    modifier: Modifier,
    options: BasicTextFieldOptions,
) -> NodeId {
    TextFieldNode(state, modifier, options, None, false)
}

/// The field's node, and the handles and caret tracking around it. With
/// `decorator`, the decoration box sharing those refs takes the field's
/// input, focus and semantics. A `secure` field holds a secret.
#[composable]
pub(crate) fn TextFieldNode(
    state: TextFieldState,
    modifier: Modifier,
    options: BasicTextFieldOptions,
    decorator: Option<TextFieldRefs>,
    secure: bool,
) -> NodeId {
    #[cfg(feature = "localization")]
    let options = BasicTextFieldOptions {
        text_style: crate::localization::apply_text_locale(options.text_style),
        ..options
    };
    state.with_text(|_| ());
    let _selection = state.selection();

    let controller =
        remember(TextFieldHandleController::new).with(TextFieldHandleController::clone);

    let modal_depth = crate::modal::local_modal_depth().current();
    let selection_colors = crate::local_text_selection_colors().current();
    let mut text_field_element = TextFieldElement::new(state, options.text_style.clone())
        .with_cursor_color(options.cursor_color)
        .with_selection_color(selection_colors.background_color)
        .with_line_limits(options.line_limits)
        .with_show_keyboard_on_focus(options.show_keyboard_on_focus)
        .with_keyboard(options.keyboard_options, options.on_keyboard_action)
        .with_input_transformation(options.input_transformation)
        .with_output_transformation(options.output_transformation)
        .secure(secure)
        .with_handle_controller(controller.clone())
        .with_modal_depth(modal_depth);
    if let Some(refs) = decorator {
        text_field_element = text_field_element.decorated_by(refs);
    }

    let text_field_modifier = modifier_element(text_field_element);
    let final_modifier = Modifier::from_dyn_element(text_field_modifier);
    let combined_modifier = modifier.then(final_modifier);

    let node = Layout(combined_modifier, EmptyMeasurePolicy, || {});

    BringCaretIntoView(state, options.text_style.clone(), controller.clone());

    SelectionHandles(
        state,
        options.text_style,
        controller,
        selection_colors.handle_color,
        secure,
    );

    node
}

#[cfg(test)]
#[path = "tests/basic_text_field_options_tests.rs"]
mod options_tests;

/// Window-space rect of the field's caret (the cursor line at byte `offset`),
/// derived from the field's published handle [`TextFieldHandleMetrics`]. Its top
/// is the top of the caret's visual line; its height is one line.
fn caret_window_rect(
    text: &str,
    style: &TextStyle,
    metrics: &TextFieldHandleMetrics,
    offset: usize,
) -> Rect {
    caret_window_geometry(text, style, metrics, offset, LineAffinity::Upstream).rect
}

/// Consumer half of bug 2: while the field is focused, asks the nearest scroll
/// container (via [`local_bring_into_view_responder`]) to scroll the caret clear
/// of the on-screen keyboard ([`local_ime_insets`]).
///
/// The request is triggered only by focus, caret movement, or a change in the
/// keyboard inset — never by scrolling — so the user is never yanked back while
/// deliberately scrolling the field out of view. The caret rect handed to the
/// responder is always recomputed from the live metrics, so the scroll delta is
/// correct even as the keyboard animates in.
#[composable]
fn BringCaretIntoView(
    state: TextFieldState,
    style: TextStyle,
    controller: TextFieldHandleController,
) {
    let Some(metrics) = controller.metrics() else {
        return;
    };
    let ime_bottom = local_ime_insets().current().bottom;
    let responder = local_bring_into_view_responder().current();

    let previous: Rc<Cell<Option<(usize, usize, i64)>>> =
        remember(|| Rc::new(Cell::new(None))).with(Rc::clone);

    if !metrics.focused {
        previous.set(None);
        return;
    }
    let Some(responder) = responder else {
        return;
    };

    let presentation = controller.presentation(state);
    let selection = state.selection();

    let key = (
        selection.start,
        selection.end,
        (ime_bottom * 4.0).round() as i64,
    );
    SideEffect(move || {
        if previous.get() == Some(key) {
            return;
        }
        previous.set(Some(key));
        let Some(metrics) = controller.metrics_now() else {
            return;
        };
        let caret = caret_window_rect(
            presentation.text(),
            &style,
            &metrics,
            presentation.to_shown(selection.start),
        );
        responder.bring_into_view(caret, ime_bottom);
    });
}

/// Emits selection/cursor handles for a focused field entered through any
/// primary pointer. Keyboard-only focus keeps a clean caret.
// The handles are drawn in `handle_color`.
#[composable]
fn SelectionHandles(
    state: TextFieldState,
    style: TextStyle,
    controller: TextFieldHandleController,
    handle_color: Color,
    secure: bool,
) {
    let selection = state.selection();
    let current_range = (selection.min(), selection.max());
    let active_press = controller.press();

    let menu_open = remember(|| mutableStateOf(true)).with(|state| *state);
    let caret_menu_open = remember(|| mutableStateOf(false)).with(|state| *state);
    let caret_menu_offset: Rc<Cell<usize>> =
        remember(|| Rc::new(Cell::new(0usize))).with(Rc::clone);
    let previous_range: Rc<Cell<(usize, usize)>> =
        remember(|| Rc::new(Cell::new(current_range))).with(Rc::clone);
    {
        let previous_range = Rc::clone(&previous_range);
        SideEffect(move || {
            if previous_range.get() != current_range {
                previous_range.set(current_range);
                menu_open.set(true);
            }
        });
    }
    {
        let caret_menu_offset = Rc::clone(&caret_menu_offset);
        let caret_start = selection.start;
        SideEffect(move || {
            if caret_menu_open.value()
                && (!selection.collapsed() || caret_start != caret_menu_offset.get())
            {
                caret_menu_open.set(false);
            }
        });
    }

    let Some(metrics) = controller.metrics() else {
        return;
    };
    if !metrics.focused || !metrics.direct_manipulation {
        return;
    }
    // Past the gate the handles are on screen and have to travel with the
    // field, so from here the scope follows its position too.
    let Some(metrics) = controller.live_metrics() else {
        return;
    };

    let presentation = controller.presentation(state);
    let text = presentation.text();

    let press_watcher: Rc<Cell<Option<(u32, u32)>>> =
        remember(|| Rc::new(Cell::new(None))).with(Rc::clone);
    let press_watcher_ref: Rc<RefCell<Option<Rc<LongPressWatcher>>>> =
        remember(|| Rc::new(RefCell::new(None))).with(Rc::clone);
    match active_press {
        Some(press) => {
            let key = (press.start.x.to_bits(), press.start.y.to_bits());
            if press_watcher.get() != Some(key) {
                press_watcher.set(Some(key));
                let watcher = Rc::new(LongPressWatcher {
                    controller: controller.clone(),
                    state,
                    style: style.clone(),
                    start: press.start,
                    start_nanos: Cell::new(None),
                    registration: RefCell::new(None),
                    frame_clock: cranpose_core::with_current_composer(|composer| {
                        composer.runtime_handle()
                    })
                    .frame_clock(),
                });
                watcher.arm();
                *press_watcher_ref.borrow_mut() = Some(watcher);
            }
        }
        None => {
            press_watcher.set(None);
            press_watcher_ref.borrow_mut().take();
        }
    }

    let drag_pos: MutableState<Option<Point>> =
        remember(|| mutableStateOf(None::<Point>)).with(|state| *state);
    let drag_bias: Rc<Cell<Option<HandleGrabOffset>>> =
        remember(|| Rc::new(Cell::new(None))).with(Rc::clone);
    let last_dragged: Rc<Cell<Option<HandleKind>>> =
        remember(|| Rc::new(Cell::new(None))).with(Rc::clone);
    let menu_anchor_range: Rc<Cell<(usize, usize)>> =
        remember(|| Rc::new(Cell::new(current_range))).with(Rc::clone);
    {
        let last_dragged = Rc::clone(&last_dragged);
        let menu_anchor_range = Rc::clone(&menu_anchor_range);
        SideEffect(move || {
            if menu_anchor_range.get() != current_range {
                menu_anchor_range.set(current_range);
                if drag_pos.value().is_none() {
                    last_dragged.set(None);
                }
            }
        });
    }
    let cursor_tip_y: Rc<Cell<f32>> = remember(|| Rc::new(Cell::new(0.0f32))).with(Rc::clone);
    let start_tip_y: Rc<Cell<f32>> = remember(|| Rc::new(Cell::new(0.0f32))).with(Rc::clone);
    let end_tip_y: Rc<Cell<f32>> = remember(|| Rc::new(Cell::new(0.0f32))).with(Rc::clone);

    if selection.collapsed() {
        let caret = caret_window_geometry(
            text,
            &style,
            &metrics,
            presentation.to_shown(selection.start),
            LineAffinity::Upstream,
        );
        let to_window = field_to_window(&controller, metrics.local_to_window);
        let on_drag = drag_caret_closure(state, style.clone(), controller, Rc::clone(&drag_bias));
        let open_caret_menu = {
            let caret_menu_offset = Rc::clone(&caret_menu_offset);
            move || {
                caret_menu_offset.set(state.selection().start);
                caret_menu_open.set(true);
            }
        };
        let on_tap = open_caret_menu.clone();
        let on_long_press = open_caret_menu;
        let grab_bias = Rc::clone(&drag_bias);
        let end_bias = Rc::clone(&drag_bias);
        cursor_tip_y.set(caret.tip.y);
        let tip_y = Rc::clone(&cursor_tip_y);
        SelectionHandle(
            HandleKind::Cursor,
            caret.local,
            to_window,
            caret.rect.height,
            HANDLE_RADIUS,
            handle_color,
            move |pos| {
                track_handle_grab(&grab_bias, HandleKind::Cursor, tip_y.get(), pos.y);
                drag_pos.set(Some(pos));
                on_drag(pos);
            },
            move || {
                drag_pos.set(None);
                end_bias.set(None);
                crate::cursor_animation::reset_cursor_blink();
            },
            on_long_press,
            on_tap,
        );

        if caret_menu_open.value() {
            let can_paste = clipboard_can_paste();
            let can_undo = state.can_undo();
            let can_redo = state.can_redo();
            let undo_state = state;
            let redo_state = state;
            CaretActionMenu(
                MenuAnchor {
                    center_x: caret.tip.x,
                    line_top: caret.rect.y,
                    line_bottom: caret.rect.y + caret.rect.height,
                },
                drag_pos.value().is_none(),
                can_paste,
                can_undo,
                can_redo,
                move || {
                    clipboard_paste_into_focus();
                    caret_menu_open.set(false);
                },
                move || {
                    dispatch_select_all();
                    caret_menu_open.set(false);
                },
                move || {
                    undo_state.undo();
                    crate::request_render_invalidation();
                    caret_menu_open.set(false);
                },
                move || {
                    redo_state.redo();
                    crate::request_render_invalidation();
                    caret_menu_open.set(false);
                },
            );
        }
    } else {
        let (start, end) = presentation.range_to_shown(selection);
        let start = caret_window_geometry(text, &style, &metrics, start, LineAffinity::Downstream);
        let end = caret_window_geometry(text, &style, &metrics, end, LineAffinity::Upstream);

        let last_dragged_start = Rc::clone(&last_dragged);
        let last_dragged_end = Rc::clone(&last_dragged);
        let on_drag_start = drag_edge_closure(
            HandleKind::SelectionStart,
            state,
            style.clone(),
            controller.clone(),
            Rc::clone(&drag_bias),
        );
        let grab_bias = Rc::clone(&drag_bias);
        let end_bias = Rc::clone(&drag_bias);
        start_tip_y.set(start.tip.y);
        let start_tip_live = Rc::clone(&start_tip_y);
        SelectionHandle(
            HandleKind::SelectionStart,
            start.local,
            field_to_window(&controller, metrics.local_to_window),
            start.rect.height,
            HANDLE_RADIUS,
            handle_color,
            move |pos| {
                track_handle_grab(
                    &grab_bias,
                    HandleKind::SelectionStart,
                    start_tip_live.get(),
                    pos.y,
                );
                last_dragged_start.set(Some(HandleKind::SelectionStart));
                drag_pos.set(Some(pos));
                on_drag_start(pos);
            },
            move || {
                drag_pos.set(None);
                end_bias.set(None);
            },
            move || menu_open.set(true),
            move || menu_open.set(true),
        );

        let on_drag_end = drag_edge_closure(
            HandleKind::SelectionEnd,
            state,
            style.clone(),
            controller.clone(),
            Rc::clone(&drag_bias),
        );
        let grab_bias = Rc::clone(&drag_bias);
        let end_bias = Rc::clone(&drag_bias);
        end_tip_y.set(end.tip.y);
        let end_tip_live = Rc::clone(&end_tip_y);
        SelectionHandle(
            HandleKind::SelectionEnd,
            end.local,
            field_to_window(&controller, metrics.local_to_window),
            end.rect.height,
            HANDLE_RADIUS,
            handle_color,
            move |pos| {
                track_handle_grab(
                    &grab_bias,
                    HandleKind::SelectionEnd,
                    end_tip_live.get(),
                    pos.y,
                );
                last_dragged_end.set(Some(HandleKind::SelectionEnd));
                drag_pos.set(Some(pos));
                on_drag_end(pos);
            },
            move || {
                drag_pos.set(None);
                end_bias.set(None);
            },
            move || menu_open.set(true),
            move || menu_open.set(true),
        );

        if menu_open.value() {
            let can_paste = clipboard_can_paste();
            let slide_point = if controller.gesture_claimed() {
                active_press.map(|press| press.position)
            } else {
                None
            };
            let (center_x, caret_rect) = match last_dragged.get() {
                Some(HandleKind::SelectionStart) => (start.tip.x, start.rect),
                Some(HandleKind::SelectionEnd | HandleKind::Cursor) => (end.tip.x, end.rect),
                None => ((start.tip.x + end.tip.x) * 0.5, start.rect),
            };
            TextSelectionMenu(
                MenuAnchor {
                    center_x,
                    line_top: caret_rect.y,
                    line_bottom: caret_rect.y + caret_rect.height,
                },
                drag_pos.value().is_none(),
                slide_point,
                !secure,
                can_paste,
                move || {
                    if let Some(text) = dispatch_copy() {
                        clipboard_write_text(&text);
                    }
                    menu_open.set(false);
                },
                move || {
                    if let Some(text) = dispatch_cut() {
                        clipboard_write_text(&text);
                    }
                    menu_open.set(false);
                },
                move || {
                    clipboard_paste_into_focus();
                    menu_open.set(false);
                },
                move || {
                    dispatch_select_all();
                    menu_open.set(false);
                },
            );
        }
    }

    let loupe = drag_loupe(drag_pos.value(), drag_bias.get(), text, &style, &metrics);
    SelectionLoupe(loupe);
}

// Where the loupe of a handle drag with the finger at `finger` looks: at the
// line of the caret the drag puts there. None while no drag runs.
fn drag_loupe(
    finger: Option<Point>,
    grab: Option<HandleGrabOffset>,
    text: &str,
    style: &TextStyle,
    metrics: &TextFieldHandleMetrics,
) -> Option<LoupeTarget> {
    let finger = finger?;
    let bias = grab.map_or(0.0, |grab| grab.bias());
    let offset = window_pos_to_offset(text, style, metrics, finger, bias);
    let caret = caret_window_geometry(text, style, metrics, offset, LineAffinity::Upstream);
    loupe_target_for_drag(finger, caret.rect.y + caret.rect.height, caret.rect.height)
}

fn track_handle_grab(
    drag_bias: &Cell<Option<HandleGrabOffset>>,
    kind: HandleKind,
    handle_tip_y: f32,
    finger_y: f32,
) -> f32 {
    let drifts = kind != HandleKind::SelectionStart;
    let mut grab = drag_bias
        .get()
        .unwrap_or_else(|| HandleGrabOffset::begin_for(handle_tip_y, finger_y, drifts));
    let bias = grab.track(finger_y);
    drag_bias.set(Some(grab));
    bias
}

/// Builds the drag handler for the collapsed cursor handle: moves the caret to
/// the dragged position. `drag_bias` is the finger-to-line offset captured at
/// the grab (see [`window_pos_to_offset`]).
fn drag_caret_closure(
    state: TextFieldState,
    style: TextStyle,
    controller: TextFieldHandleController,
    drag_bias: Rc<Cell<Option<HandleGrabOffset>>>,
) -> Rc<dyn Fn(Point)> {
    Rc::new(move |window_pos: Point| {
        let Some(metrics) = controller.metrics() else {
            return;
        };
        let presentation = controller.presentation(state);
        let bias = drag_bias.get().map_or(0.0, |grab| grab.bias());
        let offset = presentation.to_source(window_pos_to_offset(
            presentation.text(),
            &style,
            &metrics,
            window_pos,
            bias,
        ));
        state.set_selection(TextRange::new(offset, offset));
        crate::cursor_animation::suspend_cursor_blink();
        crate::request_render_invalidation();
    })
}

/// Builds the drag handler for a selection start/end handle: extends the
/// selection to the dragged position while keeping the opposite edge fixed and
/// never letting the edges cross. `drag_bias` as in [`drag_caret_closure`].
fn drag_edge_closure(
    dragged: HandleKind,
    state: TextFieldState,
    style: TextStyle,
    controller: TextFieldHandleController,
    drag_bias: Rc<Cell<Option<HandleGrabOffset>>>,
) -> Rc<dyn Fn(Point)> {
    Rc::new(move |window_pos: Point| {
        let Some(metrics) = controller.metrics() else {
            return;
        };
        let presentation = controller.presentation(state);
        let bias = drag_bias.get().map_or(0.0, |grab| grab.bias());
        let dragged_offset = presentation.to_source(window_pos_to_offset(
            presentation.text(),
            &style,
            &metrics,
            window_pos,
            bias,
        ));
        let selection = state.selection();
        let fixed_edge = match dragged {
            HandleKind::SelectionStart => selection.max(),
            _ => selection.min(),
        };
        let (min, max) = selection_after_handle_drag(
            dragged,
            fixed_edge,
            dragged_offset,
            state.with_text(str::len),
        );
        state.set_selection(TextRange::new(min, max));
        crate::request_render_invalidation();
    })
}

#[cfg(test)]
#[path = "tests/basic_text_field_tests.rs"]
mod tests;
