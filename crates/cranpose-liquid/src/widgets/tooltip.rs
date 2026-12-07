//! A short label above a control, as Compose's `TooltipBox` with a
//! `PlainTooltip`.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{
    MutableState, RuntimeHandle, State, internal::FrameCallbackRegistration, mutableStateOf,
    remember, rememberMutableStateOf, with_current_composer,
};
use cranpose_foundation::LiveRegionMode;
use cranpose_macros::composable;
use cranpose_ui::{
    FocusWithin, Layout, Modifier, Rect, Size, Text, TextStyle, rememberMutableInteractionSource,
    widgets::{Box, BoxSpec, Popup, local_popup_viewport},
};
use cranpose_ui_graphics::{Brush, CornerRadii, Point};
use cranpose_ui_layout::{
    Constraints, Measurables, MeasurePolicy, MeasureResult, MeasureScope, Placement,
};

use crate::theme::{liquid_colors, liquid_typography};

/// How long a tooltip that a long press showed stays, as Compose's.
const LONG_PRESS_SHOWN_NANOS: u64 = 1_500_000_000;
/// The space between the tooltip and its control.
const GAP: f32 = 4.0;
// The space between a control and the tooltip below it or right of it while
// the pointer rests on the control: a system arrow reaches about 20 points
// below its tip and 12 right of it, and the tooltip stays clear of it.
const POINTER_ROOM: f32 = 24.0;
/// The space a tooltip keeps from the window's edges.
const EDGE: f32 = 8.0;
const CORNER_RADIUS: f32 = 6.0;

/// Shows `tooltip` above `content` while the pointer rests on it, while a
/// control in it has keyboard focus, and for a moment after a long press on
/// it. A screen reader asks for the tooltip with the long press action named
/// `reader_label` ("Show tooltip", in the app's language) and hears it read
/// out.
///
/// Compose's `TooltipBox(tooltip = { PlainTooltip { Text(…) } })`.
#[composable]
pub fn LiquidTooltipBox(
    tooltip: impl Into<String>,
    reader_label: impl Into<String>,
    modifier: Modifier,
    content: impl FnMut() + 'static,
) {
    let tooltip = tooltip.into();
    let hover = rememberMutableInteractionSource();
    // One slot for the states the tooltip keeps; `hovered` follows the
    // interaction source on every pass.
    let (focused, long_pressed) =
        remember(|| (mutableStateOf(false), mutableStateOf(false))).with(|states| *states);
    let shown = Shown {
        hovered: hover.collectIsHoveredAsState(),
        focused,
        long_pressed,
    };
    let anchor = rememberMutableStateOf(|| Rect::EMPTY);
    let timer = remember(|| Rc::new(RefCell::new(None))).with(Rc::clone);
    let runtime = with_current_composer(|composer| composer.runtime_handle());
    let wrapper = modifier
        .report_window_rect_state(anchor)
        .hoverable(hover, true)
        .on_long_press(reader_label, move || {
            long_pressed.set(true);
            hide_later(&timer, &runtime, long_pressed);
        });
    let mut content = content;
    Box(wrapper, BoxSpec::default(), move || {
        FocusWithin(move |inside| focused.set(inside), &mut content);
        Tooltip(tooltip.clone(), shown, anchor);
    });
}

/// Why the tooltip shows.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    hovered: State<bool>,
    focused: MutableState<bool>,
    long_pressed: MutableState<bool>,
}

/// Clears `long_pressed` once the tooltip has stayed its time in frames.
fn hide_later(
    timer: &Rc<RefCell<Option<FrameCallbackRegistration>>>,
    runtime: &RuntimeHandle,
    long_pressed: MutableState<bool>,
) {
    fn watch(
        timer: Rc<RefCell<Option<FrameCallbackRegistration>>>,
        runtime: RuntimeHandle,
        long_pressed: MutableState<bool>,
        started: Option<u64>,
    ) {
        let next = runtime.clone();
        let slot = Rc::clone(&timer);
        let registration = runtime.frame_clock().with_frame_nanos(move |frame_nanos| {
            slot.borrow_mut().take();
            let started = started.unwrap_or(frame_nanos);
            if frame_nanos.saturating_sub(started) < LONG_PRESS_SHOWN_NANOS {
                watch(slot, next, long_pressed, Some(started));
            } else {
                long_pressed.set(false);
            }
        });
        *timer.borrow_mut() = Some(registration);
    }
    watch(Rc::clone(timer), runtime.clone(), long_pressed, None);
}

#[composable]
fn Tooltip(tooltip: String, shown: Shown, anchor: MutableState<Rect>) {
    if !(shown.hovered.value() || shown.focused.get() || shown.long_pressed.get()) {
        return;
    }
    let placement = TooltipPlacement {
        anchor: anchor.get(),
        viewport: local_popup_viewport().current().get(),
        pointer_room: if shown.hovered.value() {
            POINTER_ROOM
        } else {
            GAP
        },
    };
    let colors = liquid_colors();
    // Inverse colors, as a tooltip stands apart from the screen under it.
    let (background, foreground) = (colors.label, colors.background);
    let caption = liquid_typography().caption1;
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            color: Some(foreground),
            ..caption.span_style
        },
        ..caption
    };
    Popup(Rect::EMPTY, Point::ZERO, move || {
        let tooltip = tooltip.clone();
        let style = style.clone();
        Layout(
            Modifier::empty().size(placement.viewport),
            placement,
            move || {
                Text(
                    tooltip.clone(),
                    Modifier::empty()
                        .draw_behind(move |scope| {
                            scope.draw_round_rect(
                                Brush::solid(background),
                                CornerRadii::uniform(CORNER_RADIUS),
                            );
                        })
                        .padding_horizontal(8.0)
                        .padding_vertical(4.0)
                        .live_region(LiveRegionMode::Polite),
                    style.clone(),
                );
            },
        );
    });
}

/// Puts the tooltip above its control, centred on it and inside the window,
/// else below the control, else beside it, `pointer_room` clear of a pointer.
#[derive(Clone, Copy, PartialEq)]
struct TooltipPlacement {
    anchor: Rect,
    viewport: Size,
    pointer_room: f32,
}

impl MeasurePolicy for TooltipPlacement {
    fn measure(
        &self,
        _scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        _constraints: Constraints,
    ) -> MeasureResult {
        let Self {
            anchor,
            viewport,
            pointer_room,
        } = *self;
        let loose = Constraints {
            min_width: 0.0,
            max_width: (viewport.width - EDGE * 2.0).max(0.0),
            min_height: 0.0,
            max_height: viewport.height,
        };
        let placements = measurables
            .iter()
            .map(|measurable| {
                let placeable = measurable.measure(loose);
                let (width, height) = (placeable.width(), placeable.height());
                let inside =
                    |start: f32, size: f32, extent: f32| start.min(extent - EDGE - size).max(EDGE);
                let centred_x = inside(
                    anchor.x + (anchor.width - width) * 0.5,
                    width,
                    viewport.width,
                );
                let above = anchor.y - GAP - height;
                let under = anchor.y + anchor.height + pointer_room;
                let (x, y) = if above >= EDGE {
                    (centred_x, above)
                } else if under + height <= viewport.height - EDGE {
                    (centred_x, under)
                } else {
                    let left = anchor.x - GAP - width;
                    let x = if left >= EDGE {
                        left
                    } else {
                        inside(
                            anchor.x + anchor.width + pointer_room,
                            width,
                            viewport.width,
                        )
                    };
                    let centred_y = anchor.y + (anchor.height - height) * 0.5;
                    (x, inside(centred_y, height, viewport.height))
                };
                Placement::new(placeable.node_id(), x, y, 0.0)
            })
            .collect();
        MeasureResult::new(viewport, placements)
    }

    fn min_intrinsic_width(&self, _measurables: Measurables<'_>, _height: f32) -> f32 {
        self.viewport.width
    }

    fn max_intrinsic_width(&self, _measurables: Measurables<'_>, _height: f32) -> f32 {
        self.viewport.width
    }

    fn min_intrinsic_height(&self, _measurables: Measurables<'_>, _width: f32) -> f32 {
        self.viewport.height
    }

    fn max_intrinsic_height(&self, _measurables: Measurables<'_>, _width: f32) -> f32 {
        self.viewport.height
    }
}
