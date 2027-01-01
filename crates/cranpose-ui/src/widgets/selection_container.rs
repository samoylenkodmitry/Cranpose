//! [`SelectionContainer`] and [`DisableSelection`]: read-only text a person
//! can select and copy.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    CompositionLocal, CompositionLocalProvider, DisposableEffect, MutableState, remember,
    rememberMutableStateOf, with_current_composer,
};
use cranpose_foundation::modifier_element;
use cranpose_ui_graphics::{Color, CursorIcon, Point};

use crate::{
    PointerEventKind, PointerInputScope, composable,
    modifier::{Brush, Modifier},
    modifier_nodes::SelectableTextElement,
    safe_area::local_safe_area_insets,
    selection_container::{
        SelectableGeometry, SelectableHandleEdge, SelectionGesture, SelectionRegistrar,
        TextSelection,
    },
    text::{AnnotatedString, SharedTextStyle, TextLayoutOptions},
    text_menu_session::{offers_text_menu, present_text_menu},
    text_selection::{HANDLE_RADIUS, HandleGrabOffset, HandleKind},
    widgets::{
        Box, BoxSpec, LiquidTextMenu, MenuAnchor, SelectionHandle, SelectionLoupe, TextMenuItem,
        loupe_target_for_drag,
        text_selection_menu::{ClickedTextMenu, MenuPlace},
    },
};

/// The container the `Text` composed here selects in: set by
/// [`SelectionContainer`], cleared by [`DisableSelection`].
pub fn local_selection_registrar() -> CompositionLocal<Option<SelectionRegistrar>> {
    crate::environment_locals::cached_local(
        |locals| &locals.selection_registrar,
        new_selection_registrar_local,
    )
}

fn new_selection_registrar_local() -> CompositionLocal<Option<SelectionRegistrar>> {
    crate::thread_state::cells(|cells| cells.has_selection_registrar.set(true));
    cranpose_core::compositionLocalOf(|| None)
}

#[inline]
pub(crate) fn current_selection_registrar() -> Option<SelectionRegistrar> {
    if !crate::thread_state::cells(|cells| cells.has_selection_registrar.get()) {
        return None;
    }
    current_selection_registrar_slow()
}

// The container a text composed here selects in. Out of line: the read of a
// composition local is 3 KB of wasm, and each text function that asked took a
// copy of it.
#[cold]
#[inline(never)]
fn current_selection_registrar_slow() -> Option<SelectionRegistrar> {
    crate::environment_locals::current_optional_local(|locals| &locals.selection_registrar)
}

/// Lets users select and copy text across the content. A mouse drag selects a
/// range; double and triple clicks select a word and a line; Shift+Click
/// extends the selection. A touch hold starts selection with draggable start
/// and end handles and opens the text menu. Ctrl+C and Ctrl+A use the copy and
/// select-all actions; macOS uses Cmd. Escape clears the selection.
///
/// Wrap excluded content in [`DisableSelection`]. The content reads its
/// container through [`local_selection_registrar`], whose
/// [`select`](SelectionRegistrar::select) selects text from code.
///
/// # Example
///
/// ```rust
/// use cranpose_ui::{widgets::SelectionContainer, *};
///
/// #[composable]
/// fn Article() {
///     SelectionContainer(Modifier::empty(), || {
///         Text(
///             "Select and copy this text.",
///             Modifier::empty(),
///             TextStyle::default(),
///         );
///     });
/// }
/// ```
#[composable]
pub fn SelectionContainer(modifier: Modifier, content: impl FnMut() + 'static) {
    SelectableContent(modifier, None, content);
}

/// Adds application actions to the same menu as Copy and Select All.
/// The builder receives the current byte offsets, including reversed selections.
/// Cranpose closes the selection before invoking an action.
#[composable]
pub fn SelectionContainerWithActions(
    modifier: Modifier,
    actions: impl Fn(TextSelection) -> Vec<TextMenuItem> + 'static,
    content: impl FnMut() + 'static,
) {
    SelectableContent(modifier, Some(Rc::new(actions)), content);
}

type SelectionActions = Rc<dyn Fn(TextSelection) -> Vec<TextMenuItem>>;

#[composable(no_skip)]
fn SelectableContent(
    modifier: Modifier,
    actions: Option<SelectionActions>,
    content: impl FnMut() + 'static,
) {
    let selection = rememberMutableStateOf(|| None::<TextSelection>);
    let menu = rememberMutableStateOf(|| None);
    let direct_manipulation = rememberMutableStateOf(|| false);
    let drag_pos = rememberMutableStateOf(|| None::<(HandleKind, Point)>);
    let registrar = remember(move || SelectionRegistrar::new(selection)).with(Clone::clone);
    let frame_clock = with_current_composer(|composer| composer.runtime_handle()).frame_clock();
    let gesture = {
        let registrar = registrar.clone();
        remember(move || {
            let gesture = Rc::new(SelectionGesture::new(
                registrar.clone(),
                frame_clock,
                menu,
                direct_manipulation,
            ));
            registrar.bind_gesture(&gesture);
            gesture
        })
        .with(Rc::clone)
    };
    {
        let gesture = Rc::clone(&gesture);
        crate::UnhandledKeyEvents(move |event| gesture.on_key(event));
    }
    let content = Rc::new(RefCell::new(content));
    let pointer = Rc::clone(&gesture);
    CompositionLocalProvider(
        [local_selection_registrar().provides(Some(registrar.clone()))],
        move || {
            let content = Rc::clone(&content);
            Box(
                modifier
                    .report_window_coordinates(pointer.window_sink())
                    .pointer_input((), move |scope| {
                        select_with_pointer(scope, Rc::clone(&pointer))
                    }),
                BoxSpec::default(),
                move || (content.borrow_mut())(),
            );
        },
    );
    if direct_manipulation.get() {
        SelectionContainerHandles(&registrar, &gesture, drag_pos);
    }
    if let Some(place) = menu.get() {
        let menu_visible = drag_pos.get().is_none();
        selection_menu(&registrar, &gesture, place, menu_visible, actions);
    }
}

struct HandleContext<'a> {
    registrar: &'a SelectionRegistrar,
    gesture: &'a Rc<SelectionGesture>,
    handle_color: Color,
    top_inset: f32,
    drag_pos: MutableState<Option<(HandleKind, Point)>>,
    drag_bias: &'a Rc<Cell<Option<HandleGrabOffset>>>,
}

#[composable(no_skip)]
fn ContainerSelectionHandle(
    kind: HandleKind,
    edge: &SelectableHandleEdge,
    ctx: &HandleContext<'_>,
) {
    let local_tip = edge.local_tip;
    let tip_registrar = ctx.registrar.clone();
    let tip = move || {
        tip_registrar
            .live_handle_edge(kind)
            .map_or(local_tip, |live| live.local_tip)
    };
    let geometry_for_window = Rc::clone(&edge.geometry);
    let window_registrar = ctx.registrar.clone();
    let to_window = move || {
        window_registrar.live_handle_edge(kind).map_or_else(
            || geometry_for_window.content_to_window(),
            |live| live.geometry.content_to_window(),
        )
    };
    let sight_registrar = ctx.registrar.clone();
    let top_inset = ctx.top_inset;
    let in_sight = move |at: Point| {
        at.y >= top_inset
            && sight_registrar
                .live_handle_edge(kind)
                .is_some_and(|live| live.geometry.shows_window_point(at))
    };
    let drag_registrar = ctx.registrar.clone();
    let grab_bias = Rc::clone(ctx.drag_bias);
    let edge_for_drag = edge.clone();
    let drag_pos = ctx.drag_pos;
    let on_drag = move |pos: Point| {
        let drifts = kind != HandleKind::SelectionStart;
        let tip_y = drag_registrar
            .live_handle_edge(kind)
            .map_or_else(|| edge_for_drag.window_tip().y, |live| live.window_tip().y);
        let mut grab = grab_bias
            .get()
            .unwrap_or_else(|| HandleGrabOffset::begin_for(tip_y, pos.y, drifts));
        let bias = grab.track(pos.y);
        grab_bias.set(Some(grab));
        drag_pos.set(Some((kind, pos)));
        drag_registrar.drag_handle(kind, Point::new(pos.x, pos.y + bias));
    };
    let end_bias = Rc::clone(ctx.drag_bias);
    let on_drag_end = move || {
        drag_pos.set(None);
        end_bias.set(None);
    };
    let open_lp = Rc::clone(ctx.gesture);
    let open_tap = Rc::clone(ctx.gesture);
    SelectionHandle(
        kind,
        tip,
        to_window,
        in_sight,
        edge.line_height,
        HANDLE_RADIUS,
        ctx.handle_color,
        on_drag,
        on_drag_end,
        move || open_lp.open_text_menu(),
        move || open_tap.open_text_menu(),
    );
}

#[composable(no_skip)]
fn SelectionContainerHandles(
    registrar: &SelectionRegistrar,
    gesture: &Rc<SelectionGesture>,
    drag_pos: MutableState<Option<(HandleKind, Point)>>,
) {
    let Some((start, end)) = registrar.handle_edges() else {
        return;
    };
    let handle_color = crate::local_text_selection_colors().current().handle_color;
    let top_inset = local_safe_area_insets().current().top;
    let drag_bias: Rc<Cell<Option<HandleGrabOffset>>> =
        remember(|| Rc::new(Cell::new(None))).with(Rc::clone);
    let ctx = HandleContext {
        registrar,
        gesture,
        handle_color,
        top_inset,
        drag_pos,
        drag_bias: &drag_bias,
    };

    ContainerSelectionHandle(HandleKind::SelectionStart, &start, &ctx);
    ContainerSelectionHandle(HandleKind::SelectionEnd, &end, &ctx);

    let loupe = drag_pos.get().and_then(|(kind, finger)| {
        let active = match kind {
            HandleKind::SelectionStart => &start,
            HandleKind::SelectionEnd | HandleKind::Cursor => &end,
        };
        loupe_target_for_drag(finger, active.window_tip().y, active.line_height)
    });
    SelectionLoupe(loupe);
}

async fn select_with_pointer(scope: PointerInputScope, gesture: Rc<SelectionGesture>) {
    scope
        .await_pointer_event_scope(|events| async move {
            loop {
                let event = events.await_pointer_event().await;
                // Clickable text can see the release before its selection container.
                if event.kind == PointerEventKind::Up && gesture.owns_release() {
                    gesture.on_up();
                    event.consume();
                    continue;
                }
                if event.is_consumed() {
                    if event.kind == PointerEventKind::Up {
                        gesture.on_cancel();
                    }
                    continue;
                }
                match event.kind {
                    PointerEventKind::Down => gesture.on_down(&event),
                    PointerEventKind::Move => {
                        if gesture.on_move(&event) {
                            event.consume();
                        }
                    }
                    PointerEventKind::Up => gesture.on_up(),
                    PointerEventKind::Cancel => gesture.on_cancel(),
                    PointerEventKind::ButtonDown(_) if event.is_secondary_click() => {
                        gesture.on_secondary_click(&event);
                        event.consume();
                    }
                    _ => {}
                }
            }
        })
        .await;
}

fn selection_menu(
    registrar: &SelectionRegistrar,
    gesture: &Rc<SelectionGesture>,
    place: MenuPlace,
    visible: bool,
    actions: Option<SelectionActions>,
) {
    let line = registrar.first_highlight_in_window();
    let mut items = Vec::new();
    if line.is_some() {
        let copy = Rc::clone(gesture);
        items.push(TextMenuItem::new(
            crate::UiString::Copy.resolve(),
            move || {
                copy.copy();
                match place {
                    MenuPlace::Text => copy.dismiss(),
                    MenuPlace::Click(_) => copy.close_menu(),
                }
            },
        ));
    }
    if line.is_some()
        && let Some(actions) = actions
        && let Some(selection) = registrar.selection()
    {
        for item in actions(selection) {
            let owner = Rc::clone(gesture);
            items.push(TextMenuItem::new(item.label, move || {
                if owner.accepts(selection) {
                    owner.dismiss();
                    (item.action)();
                }
            }));
        }
    }
    if registrar.leaves_out() {
        let (everything, gesture) = (registrar.clone(), Rc::clone(gesture));
        items.push(TextMenuItem::new(
            crate::UiString::SelectAll.resolve(),
            move || {
                everything.select_all();
                if let MenuPlace::Click(_) = place {
                    gesture.close_menu();
                }
            },
        ));
    }
    let request = gesture.menu_request(place, line);
    if offers_text_menu(request) {
        let gesture = Rc::clone(gesture);
        items.push(TextMenuItem::system_menu(move || {
            gesture.close_menu();
            present_text_menu(request);
        }));
    }
    match (place, line) {
        (MenuPlace::Click(at), _) => {
            let gesture = Rc::clone(gesture);
            ClickedTextMenu(at, items, move || gesture.close_menu());
        }
        (MenuPlace::Text, Some(line)) => {
            let anchor = MenuAnchor {
                center_x: line.x + line.width * 0.5,
                line_top: line.y,
                line_bottom: line.y + line.height,
            };
            LiquidTextMenu(anchor, visible, items);
        }
        (MenuPlace::Text, None) => {}
    }
}

/// Leaves the `Text` inside `content` out of the enclosing
/// [`SelectionContainer`], as Jetpack Compose's `DisableSelection` does.
#[composable]
pub fn DisableSelection(content: impl FnOnce()) {
    CompositionLocalProvider([local_selection_registrar().provides(None)], content);
}

#[composable]
pub(crate) fn selectable_text(
    registrar: SelectionRegistrar,
    modifier: Modifier,
    text: AnnotatedString,
    style: SharedTextStyle,
    options: TextLayoutOptions,
) -> Modifier {
    let key = {
        let registrar = registrar.clone();
        remember(move || registrar.subscribe()).with(|key| *key)
    };
    let geometry = remember(|| Rc::new(SelectableGeometry::default())).with(Rc::clone);
    registrar.update(key, text, style, options, Rc::clone(&geometry));
    {
        let registrar = registrar.clone();
        DisposableEffect(key, move |scope| {
            scope.on_dispose(move || registrar.unsubscribe(key))
        });
    }
    let reporter = Modifier::from_dyn_element(modifier_element(SelectableTextElement::new(
        Rc::clone(&geometry),
    )));
    let highlight = crate::local_text_selection_colors()
        .current()
        .background_color;
    Modifier::empty()
        .cursor(CursorIcon::Text)
        .then(modifier)
        .then(reporter.draw_behind(move |scope| {
            geometry.set_content_size(scope.size());
            for line in registrar.highlight(key) {
                scope.draw_rect_at(line, Brush::solid(highlight));
            }
        }))
}

#[cfg(test)]
#[path = "tests/selection_container_tests.rs"]
mod tests;
