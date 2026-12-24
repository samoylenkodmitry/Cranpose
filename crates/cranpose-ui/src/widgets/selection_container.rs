//! [`SelectionContainer`] and [`DisableSelection`]: read-only text a person
//! can select and copy.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{
    CompositionLocal, CompositionLocalProvider, DisposableEffect, remember, rememberMutableStateOf,
    with_current_composer,
};
use cranpose_foundation::modifier_element;

use crate::{
    PointerEventKind, PointerInputScope, composable,
    modifier::{Brush, Modifier},
    modifier_nodes::SelectableTextElement,
    selection_container::{
        SelectableGeometry, SelectionGesture, SelectionRegistrar, TextSelection,
    },
    text::{AnnotatedString, SharedTextStyle, TextLayoutOptions},
    widgets::{
        Box, BoxSpec, LiquidTextMenu, MenuAnchor, TextMenuItem,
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
    cranpose_core::compositionLocalOf(|| None)
}

// The container a text composed here selects in. Out of line: the read of a
// composition local is 3 KB of wasm, and each text function that asked took a
// copy of it.
#[inline(never)]
pub(crate) fn current_selection_registrar() -> Option<SelectionRegistrar> {
    crate::environment_locals::current_optional_local(|locals| &locals.selection_registrar)
}

/// Lets users select and copy text across the content. A mouse drag selects a
/// range; double and triple clicks select a word and a line. A touch hold starts
/// selection and a release opens the text menu. Ctrl+C and Ctrl+A use the copy and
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
    let selection = rememberMutableStateOf(|| None::<TextSelection>);
    let menu = rememberMutableStateOf(|| None);
    let registrar = remember(move || SelectionRegistrar::new(selection)).with(Clone::clone);
    let frame_clock = with_current_composer(|composer| composer.runtime_handle()).frame_clock();
    let gesture = {
        let registrar = registrar.clone();
        remember(move || Rc::new(SelectionGesture::new(registrar, frame_clock, menu)))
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
    if let Some(place) = menu.get() {
        selection_menu(&registrar, &gesture, place);
    }
}

/// Feeds the container's pointer input to its selection gesture.
async fn select_with_pointer(scope: PointerInputScope, gesture: Rc<SelectionGesture>) {
    scope
        .await_pointer_event_scope(|events| async move {
            loop {
                let event = events.await_pointer_event().await;
                if event.is_consumed() {
                    // A control in the content took the press.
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

// The menu of the container at `place`: Copy and Select all, each of them only
// where it can act.
fn selection_menu(
    registrar: &SelectionRegistrar,
    gesture: &Rc<SelectionGesture>,
    place: MenuPlace,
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
            LiquidTextMenu(anchor, true, items);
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

/// What a `Text` in a [`SelectionContainer`] adds in front of its text: it
/// tells the container what it shows and where, and draws its part of the
/// selection behind its glyphs.
#[composable]
pub(crate) fn selectable_text(
    registrar: SelectionRegistrar,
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
    reporter.draw_behind(move |scope| {
        geometry.set_content_size(scope.size());
        for line in registrar.highlight(key) {
            scope.draw_rect_at(line, Brush::solid(highlight));
        }
    })
}

#[cfg(test)]
#[path = "tests/selection_container_tests.rs"]
mod tests;
