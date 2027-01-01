//! A modal sheet that slides up from the bottom of the window, as Compose's
//! `ModalBottomSheet`.

use std::rc::Rc;

use cranpose_core::{DisposableEffect, derivedStateOf, remember};
use cranpose_foundation::SemanticsExpand;
use cranpose_macros::composable;
use cranpose_ui::{
    Alignment, Axis, HorizontalAlignment, Modifier, NestedScroll, NestedScrollConnection,
    ScrollableState, Size,
    widgets::{
        Box, BoxSpec, Column, ColumnSpec, DialogSpec, DialogWithFadingScrim, local_popup_viewport,
    },
    window_insets,
};
use cranpose_ui_graphics::{Brush, Color, CornerRadii};

use super::{
    alert_dialog::modal_dim,
    glass_surface::sheet_material,
    sheet_state::{LiquidSheetState, MAX_WIDTH, Sheet, SheetConnection, SheetWindow},
};
use crate::{material::LiquidModifierExt, theme::liquid_colors};

// The corners at the sheet's full size, 37 points on a floating one.
const CORNER_RADIUS: f32 = 38.5;
const HANDLE_SIZE: Size = Size {
    width: 60.0,
    height: 4.2,
};
// The space above the grabber and below it.
const HANDLE_PADDING: f32 = 5.9;

// A reader opens a partly open sheet and lowers an open one.
fn sheet_actions(
    sheet: Rc<Sheet>,
    expanded: bool,
    can_lower: bool,
) -> impl Fn(&mut cranpose_ui::SemanticsConfiguration) {
    move |config| {
        let (opens, lowers) = (Rc::clone(&sheet), Rc::clone(&sheet));
        config.expand = (!expanded).then(|| {
            SemanticsExpand::new(move || {
                opens.settle_to(1.0);
                true
            })
        });
        config.collapse = can_lower.then(|| {
            SemanticsExpand::new(move || {
                lowers
                    .partial()
                    .map(|partial| lowers.settle_to(partial))
                    .is_some()
            })
        });
    }
}

/// A modal sheet holding `content` at the bottom of the window.
///
/// Show it while the app's flag is set, and clear the flag in `on_dismiss`.
/// The sheet slides up when it is composed, to half the window when its
/// content is taller than that (see
/// [`rememberLiquidSheetState`](crate::widgets::rememberLiquidSheetState)); a
/// drag moves it between that and its full height, and readers get expand and
/// collapse actions. A drag down, a tap on the scrim around it, the back
/// gesture and `state.hide()` slide it out and then call `on_dismiss`. A
/// scrolling list in the sheet hands the sheet the drag it leaves at its
/// top.
///
/// Compose's `ModalBottomSheet(onDismissRequest, sheetState)`.
#[composable]
pub fn LiquidModalBottomSheet(
    state: LiquidSheetState,
    on_dismiss: impl Fn() + 'static,
    content: impl Fn() + 'static,
) {
    let scrim = Color::BLACK.with_alpha(modal_dim());
    ModalSheet(state, None, scrim, Rc::new(on_dismiss), Rc::new(content));
}

/// A [`LiquidModalBottomSheet`] that wears the `surface` of the caller in place
/// of the sheet's glass and face, at every height, over a `scrim` of the
/// caller's colour.
///
/// `surface` draws behind the content on the modifier it gets. It runs in
/// composition. Compose's `ModalBottomSheet(containerColor, shape, scrimColor)`.
#[composable]
pub fn LiquidModalBottomSheetWithSurface(
    state: LiquidSheetState,
    surface: impl Fn(Modifier) -> Modifier + 'static,
    scrim: Color,
    on_dismiss: impl Fn() + 'static,
    content: impl Fn() + 'static,
) {
    ModalSheet(
        state,
        Some(Rc::new(surface)),
        scrim,
        Rc::new(on_dismiss),
        Rc::new(content),
    );
}

type SheetSurface = Rc<dyn Fn(Modifier) -> Modifier>;

#[composable(no_skip)]
fn ModalSheet(
    state: LiquidSheetState,
    surface: Option<SheetSurface>,
    scrim: Color,
    on_dismiss: Rc<dyn Fn()>,
    content: Rc<dyn Fn()>,
) {
    let sheet = state.0;
    *sheet.on_dismiss.borrow_mut() = on_dismiss;
    DisposableEffect((), {
        let sheet = Rc::clone(&sheet);
        move |scope| {
            sheet.open();
            scope.on_dispose(move || sheet.reset())
        }
    });
    let connection = remember({
        let sheet = Rc::clone(&sheet);
        move || Rc::new(SheetConnection(sheet)) as Rc<dyn NestedScrollConnection>
    })
    .with(Rc::clone);
    // The sheet's own surface moves it through the connection, as a list does.
    let surface_drag = remember(|| ScrollableState::new(|_| 0.0)).with(Clone::clone);
    let viewport = local_popup_viewport().current().get();
    let insets = window_insets().combined();
    sheet.enter(SheetWindow {
        width: viewport.width.min(MAX_WIDTH),
        height: viewport.height,
        top_inset: insets.top,
        bottom_inset: insets.bottom,
    });
    let expanded = sheet.expanded.get();
    let can_lower = expanded && !sheet.skip_partial;
    let bottom_inset = insets.bottom;
    let scrim_sheet = Rc::clone(&sheet);
    let dismissing = Rc::clone(&sheet);
    DialogWithFadingScrim(
        DialogSpec::default()
            .with_window_insets(false)
            .with_alignment(Alignment::BOTTOM_CENTER),
        scrim,
        move || scrim_sheet.dimming(),
        move |_reason| dismissing.hide(),
        move || {
            let sheet = Rc::clone(&sheet);
            let content = Rc::clone(&content);
            let surface = surface.clone();
            let surface_drag = surface_drag.clone();
            NestedScroll(Rc::clone(&connection), move || {
                let surface = match &surface {
                    Some(surface) => surface(Modifier::empty()),
                    None => sheet_surface(&sheet),
                };
                let modifier = sheet_size(&sheet)
                    .then(surface)
                    .scrollable(Axis::Vertical, surface_drag)
                    .semantics(sheet_actions(Rc::clone(&sheet), expanded, can_lower))
                    .padding_each(0.0, 0.0, 0.0, bottom_inset);
                let grabber = !sheet.skip_partial;
                let content = Rc::clone(&content);
                Column(
                    modifier,
                    ColumnSpec::default()
                        .horizontal_alignment(HorizontalAlignment::CenterHorizontally),
                    move || {
                        Grabber(grabber);
                        content();
                    },
                );
            });
        },
    );
}

// The sheet's layout, which follows the drag only above the lowest rest, and
// its layer, which follows it everywhere.
#[composable(no_skip)]
fn sheet_size(sheet: &Rc<Sheet>) -> Modifier {
    let raised = derivedStateOf({
        let sheet = Rc::clone(sheet);
        move || sheet.raised()
    });
    let measured = remember({
        let sheet = Rc::clone(sheet);
        move || {
            Modifier::empty().layout(move |_, content, constraints| {
                sheet.measure(raised.get(), content, constraints)
            })
        }
    })
    .with(Clone::clone);
    let layer = Rc::clone(sheet);
    measured.graphics_layer(move || layer.layer())
}

// The card's glass under the opaque face it turns into on its way to the
// top. The attached sheet is that face alone.
#[composable(no_skip)]
fn sheet_surface(sheet: &Rc<Sheet>) -> Modifier {
    let attached = {
        let sheet = Rc::clone(sheet);
        derivedStateOf(move || sheet.attachment(sheet.raised()) >= 1.0)
    };
    let colors = liquid_colors();
    let glass = if attached.get() {
        Modifier::empty()
    } else {
        Modifier::empty().glass_effect(sheet_material(colors.label, CORNER_RADIUS))
    };
    let (face, sheet) = (colors.surface, Rc::clone(sheet));
    glass.draw_behind(move |scope| {
        let attachment = sheet.attachment(sheet.raised());
        if attachment > 0.0 {
            let bottom = CORNER_RADIUS * (1.0 - attachment);
            scope.draw_round_rect(
                Brush::solid(face.with_alpha(face.a() * attachment)),
                CornerRadii {
                    top_left: CORNER_RADIUS,
                    top_right: CORNER_RADIUS,
                    bottom_right: bottom,
                    bottom_left: bottom,
                },
            );
        }
    })
}

// The strip above the content, with the grabber when `shown`.
#[composable]
fn Grabber(shown: bool) {
    let colors = liquid_colors();
    let color = colors
        .label
        .with_alpha(if colors.is_dark { 0.31 } else { 0.27 });
    Box(
        Modifier::empty()
            .padding_vertical(HANDLE_PADDING)
            .size(HANDLE_SIZE)
            .draw_behind(move |scope| {
                if shown {
                    scope.draw_round_rect(
                        Brush::solid(color),
                        CornerRadii::uniform(HANDLE_SIZE.height * 0.5),
                    );
                }
            }),
        BoxSpec::default(),
        || {},
    );
}
