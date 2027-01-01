//! BasicTextField widget for editable text input.
//!
//! This module provides the `BasicTextField` composable following Jetpack Compose's
//! `BasicTextField` pattern from `compose/foundation/foundation/src/commonMain/kotlin/androidx/compose/foundation/text/BasicTextField.kt`.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, NodeId, SideEffect, mutableStateOf, remember};
use cranpose_foundation::{
    modifier_element,
    text::{
        InputTransformation, OutputTransformation, TextFieldLineLimits, TextFieldState, TextRange,
    },
};
use cranpose_ui_graphics::{Color, CursorIcon, Point, ProjectiveTransform, Rect};

use crate::{
    caret_reveal::{ask_caret_reveal, find_keyboard},
    composable,
    keyboard_options::{KeyboardActionHandler, KeyboardOptions},
    layout::{
        core::Alignment,
        policies::{BoxMeasurePolicy, EmptyMeasurePolicy},
    },
    modifier::Modifier,
    safe_area::{local_ime_insets, local_safe_area_insets},
    text::TextStyle,
    text_field_decorator_node::TextFieldDecoratorElement,
    text_field_handle_controller::{TextFieldHandleController, TextFieldHandleMetrics},
    text_field_modifier_node::{TextFieldElement, TextFieldRefs},
    text_field_presentation::FieldPresentation,
    text_selection::{
        HANDLE_RADIUS, HandleGrabOffset, HandleKind, LineAffinity,
        selection_after_handle_drag_in_text,
    },
    widgets::{
        CaretHandle, Layout, LoupeTarget, MenuAnchor, SelectionHandle, SelectionLoupe,
        field_menu::{
            FieldMenu, ShowClickedFieldMenu, ShowFieldMenu, WatchPointer, rememberFieldMenu,
        },
        laid_caret::{LaidCaret, followed_tip},
        loupe_target_for_drag,
    },
};

// Where a caret sits: the caret laid out, the tip of its handle at the
// bottom of its line in the window, and the caret's window rect.
struct CaretPlace {
    laid: LaidCaret,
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
    let laid = LaidCaret::new(text, style, metrics.wrap_width, offset, affinity);
    let local = laid.tip(metrics);
    let rect = metrics.local_to_window.bounds_for_rect(Rect {
        x: local.x,
        y: local.y - metrics.glyph_box.1,
        width: 2.0,
        height: metrics.glyph_box.1,
    });
    CaretPlace {
        laid,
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

// Whether a handle whose text edge is at the window point `at` is in sight:
// while the field holds the focus, where the field shows and below the system
// bar `top_inset` covers, whose touches the platform keeps.
fn handle_in_sight(
    controller: &TextFieldHandleController,
    top_inset: f32,
) -> impl Fn(Point) -> bool + 'static {
    let controller = controller.clone();
    move |at| {
        controller.field_holds_focus() && at.y >= top_inset && controller.shows_window_point(at)
    }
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
    let local_x = (local.x - metrics.padding_left + metrics.scroll_offset.x).max(0.0);
    let local_y = (local.y - 0.5 * metrics.line_height - metrics.padding_top
        + metrics.scroll_offset.y)
        .max(0.0);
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
    /// Whether the caret has a handle once a pointer has put it there.
    pub caret_handle: CaretHandle,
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
            caret_handle: CaretHandle::default(),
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
        Modifier::empty()
            .cursor(CursorIcon::Text)
            .then(modifier)
            .then(Modifier::from_dyn_element(modifier_element(decorator))),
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
    let is_decorated = decorator.is_some();
    if let Some(refs) = decorator {
        text_field_element = text_field_element.decorated_by(refs);
    }

    let text_field_modifier = modifier_element(text_field_element);
    let final_modifier = Modifier::from_dyn_element(text_field_modifier);
    let combined_modifier = if is_decorated {
        modifier.then(final_modifier)
    } else {
        Modifier::empty()
            .cursor(CursorIcon::Text)
            .then(modifier)
            .then(final_modifier)
    };

    let node = Layout(combined_modifier, EmptyMeasurePolicy, || {});

    BringCaretIntoView(state, controller.clone());

    SelectionHandles(
        state,
        options.text_style,
        controller,
        options.caret_handle,
        selection_colors.handle_color,
        secure,
    );

    node
}

#[cfg(test)]
#[path = "tests/basic_text_field_options_tests.rs"]
mod options_tests;

// Asks for the caret in sight where the caret of the focused field moved or the
// keyboard changed. The request for the focus itself asks for the first one. A
// scroll asks for nothing, so the user may scroll the field away.
#[composable]
fn BringCaretIntoView(state: TextFieldState, controller: TextFieldHandleController) {
    let Some(metrics) = controller.metrics() else {
        return;
    };
    let keyboard = local_ime_insets().current().bottom;
    let seen: Rc<Cell<Option<TextRange>>> = remember(|| Rc::new(Cell::new(None))).with(Rc::clone);
    if !metrics.focused {
        seen.set(None);
        return;
    }
    let selection = state.selection();
    SideEffect(move || {
        find_keyboard(keyboard);
        if seen
            .replace(Some(selection))
            .is_some_and(|before| before != selection)
        {
            ask_caret_reveal();
        }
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
    caret_handle: CaretHandle,
    handle_color: Color,
    secure: bool,
) {
    let selection = state.selection();
    let current_range = (selection.min(), selection.max());

    let menu = rememberFieldMenu(controller.clone(), state);
    WatchPointer(caret_handle, menu.clone());

    let Some(metrics) = controller.metrics() else {
        return;
    };
    if !metrics.focused {
        return;
    }
    if !metrics.direct_manipulation {
        ShowClickedFieldMenu(menu, secure);
        return;
    }
    // Past the gate the handles are on screen and have to travel with the
    // field, so from here the scope follows its position too.
    let Some(metrics) = controller.live_metrics() else {
        return;
    };

    let presentation = controller.presentation(state);
    let text = presentation.text();
    let top_inset = local_safe_area_insets().current().top;

    let drag_pos: MutableState<Option<Point>> =
        remember(|| mutableStateOf(None::<Point>)).with(|state| *state);
    // The finger that drags a handle, or that selects after its long press.
    let finger = drag_pos.value().or_else(|| controller.touch().selecting);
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

    let menu_anchor = if selection.collapsed() {
        let caret = caret_window_geometry(
            text,
            &style,
            &metrics,
            presentation.to_shown(selection.start),
            LineAffinity::Upstream,
        );
        if caret_handle == CaretHandle::Shown {
            let to_window = field_to_window(&controller, metrics.local_to_window);
            let tip = followed_tip(caret.laid, &presentation, &style, &controller, metrics);
            let in_sight = handle_in_sight(&controller, top_inset);
            let on_drag =
                drag_caret_closure(state, style.clone(), controller, Rc::clone(&drag_bias));
            let grab_bias = Rc::clone(&drag_bias);
            let end_bias = Rc::clone(&drag_bias);
            cursor_tip_y.set(caret.tip.y);
            let tip_y = Rc::clone(&cursor_tip_y);
            SelectionHandle(
                HandleKind::Cursor,
                tip,
                to_window,
                in_sight,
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
                opener(&menu),
                opener(&menu),
            );
        }
        (caret.tip.x, caret.rect, caret.rect)
    } else {
        let (start, end) = presentation.range_to_shown(selection);
        let start = caret_window_geometry(text, &style, &metrics, start, LineAffinity::Downstream);
        let end = caret_window_geometry(text, &style, &metrics, end, LineAffinity::Upstream);
        let ctx = RangeHandleCtx {
            state,
            style: &style,
            controller: &controller,
            presentation: &presentation,
            metrics,
            top_inset,
            handle_color,
            menu: &menu,
            drag_pos,
            drag_bias: &drag_bias,
            last_dragged: &last_dragged,
        };
        FieldRangeHandle(HandleKind::SelectionStart, &start, &start_tip_y, &ctx);
        FieldRangeHandle(HandleKind::SelectionEnd, &end, &end_tip_y, &ctx);

        let (center_x, line) = match last_dragged.get() {
            Some(HandleKind::SelectionStart) => (start.tip.x, start.rect),
            Some(HandleKind::SelectionEnd | HandleKind::Cursor) => (end.tip.x, end.rect),
            None => ((start.tip.x + end.tip.x) * 0.5, start.rect),
        };
        (center_x, line, start.rect.union(end.rect))
    };
    let (center_x, line, selected) = menu_anchor;
    ShowFieldMenu(
        menu,
        MenuAnchor {
            center_x,
            line_top: line.y,
            line_bottom: line.y + line.height,
        },
        selected,
        finger.is_none(),
        secure,
    );

    let loupe = drag_loupe(finger, drag_bias.get(), text, &style, &metrics);
    SelectionLoupe(loupe);
}

struct RangeHandleCtx<'a> {
    state: TextFieldState,
    style: &'a TextStyle,
    controller: &'a TextFieldHandleController,
    presentation: &'a Rc<FieldPresentation>,
    metrics: TextFieldHandleMetrics,
    top_inset: f32,
    handle_color: Color,
    menu: &'a FieldMenu,
    drag_pos: MutableState<Option<Point>>,
    drag_bias: &'a Rc<Cell<Option<HandleGrabOffset>>>,
    last_dragged: &'a Rc<Cell<Option<HandleKind>>>,
}

#[composable(no_skip)]
fn FieldRangeHandle(
    kind: HandleKind,
    geom: &CaretPlace,
    tip_y_cell: &Rc<Cell<f32>>,
    ctx: &RangeHandleCtx<'_>,
) {
    let last_dragged = Rc::clone(ctx.last_dragged);
    let on_drag = drag_edge_closure(
        kind,
        ctx.state,
        ctx.style.clone(),
        ctx.controller.clone(),
        Rc::clone(ctx.drag_bias),
    );
    let grab_bias = Rc::clone(ctx.drag_bias);
    let end_bias = Rc::clone(ctx.drag_bias);
    tip_y_cell.set(geom.tip.y);
    let tip_live = Rc::clone(tip_y_cell);
    let drag_pos = ctx.drag_pos;
    SelectionHandle(
        kind,
        followed_tip(
            geom.laid,
            ctx.presentation,
            ctx.style,
            ctx.controller,
            ctx.metrics,
        ),
        field_to_window(ctx.controller, ctx.metrics.local_to_window),
        handle_in_sight(ctx.controller, ctx.top_inset),
        geom.rect.height,
        HANDLE_RADIUS,
        ctx.handle_color,
        move |pos| {
            track_handle_grab(&grab_bias, kind, tip_live.get(), pos.y);
            last_dragged.set(Some(kind));
            drag_pos.set(Some(pos));
            on_drag(pos);
        },
        move || {
            drag_pos.set(None);
            end_bias.set(None);
        },
        opener(ctx.menu),
        opener(ctx.menu),
    );
}

// Opens `menu` over the text for the handle of its own.
fn opener(menu: &FieldMenu) -> impl Fn() + 'static {
    let menu = menu.clone();
    move || menu.open()
}

// Where the loupe of a drag with the finger at `finger` looks: at the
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
        let Some(metrics) = controller.metrics_now() else {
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
        let Some(metrics) = controller.metrics_now() else {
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
        let (min, max) = state.with_text(|text| {
            selection_after_handle_drag_in_text(text, dragged, fixed_edge, dragged_offset)
        });
        state.set_selection(TextRange::new(min, max));
        crate::request_render_invalidation();
    })
}

#[cfg(test)]
#[path = "tests/basic_text_field_tests.rs"]
mod tests;
