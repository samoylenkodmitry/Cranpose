//! Draggable text-selection handles (accent lollipops) drawn in the top-level
//! overlay.
//!
//! A [`SelectionHandle`] renders one of the lollipop shapes from
//! [`crate::text_selection`] at a text endpoint (the caret, or a selection
//! start/end) and lets a finger drag it: a 2 dp stem spanning the line box
//! with a 16 dp dot tangent just outside it — above the line for the start
//! handle, below it for the end and cursor handles. It is composed inside a
//! popup so it draws above the field and is not clipped when it hangs
//! outside the line. The popup follows the field in the frame that moves it.
//! Positioning and drag→text-offset mapping are the caller's job (see
//! `BasicTextField`); this widget only draws the lollipop and reports the
//! window-space position of an in-progress drag.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{Composer, remember, rememberUpdatedState, with_current_composer};
use cranpose_foundation::{PointerEvent, PointerEventKind, PointerUptime};
#[cfg(test)]
use cranpose_ui_graphics::Rect;
use cranpose_ui_graphics::{Brush, Color, DrawScope, Point, ProjectiveTransform, Size, VectorPath};

use crate::{
    PointerInputScope, composable,
    modifier::Modifier,
    text_selection::{
        HANDLE_DOT_LINE_OVERLAP, HANDLE_GRAB_SLOP, HANDLE_STEM_WIDTH, HandleKind, handle_path_data,
    },
    widgets::{
        box_widget::{Box, BoxSpec},
        popup::PopupFollowing,
    },
};

/// How long (ms) the finger must rest on a handle — without moving beyond
/// [`HANDLE_LONG_PRESS_SLOP_PX`] — before it counts as a long-press. Matches
/// Android's ~500ms long-press timeout.
pub(crate) const HANDLE_LONG_PRESS_TIMEOUT_MS: i64 = 500;
/// Movement (px) tolerated during a long-press before it is treated as a drag
/// instead. Keeps a resting finger a long-press even with minor jitter.
pub(crate) const HANDLE_LONG_PRESS_SLOP_PX: f32 = 12.0;
/// Movement (px) tolerated between a handle's press and release for the gesture
/// to count as a tap (a quick press→release that did not drag the handle). A tap
/// on the collapsed cursor handle opens its action popup (Paste / Select all /
/// Undo / Redo).
pub(crate) const HANDLE_TAP_SLOP_PX: f32 = 12.0;

// Where a handle goes while its text edge is out of sight: far enough off
// the window that no part of it draws or takes a touch.
const OUT_OF_SIGHT: Point = Point {
    x: -1.0e6,
    y: -1.0e6,
};

/// Geometry of a handle's drawable lollipop: the box it occupies (which
/// doubles as its finger grab region) and where the anchor — the text edge at
/// the line BOTTOM — sits inside that box, so the caller can anchor the box at
/// `tip_endpoint - tip_in_box` to land the stem on the text edge.
struct HandleShape {
    path_data: String,
    box_size: Size,
    tip_in_box: Point,
}

/// Computes the lollipop path, box size and anchor offset for a handle,
/// expanding the box by a finger-sized grab slop so the handle is easy to
/// grab. `line_height` is the line box the stem spans, ending at the anchor
/// (the line bottom).
///
/// The box is the handle's grab region (its `Box` carries the drag pointer
/// input) and the slop rules are per kind:
///
/// * the CURSOR handle covers only its dot below the line (sides/below slop,
///   nothing above the line bottom). Its stem is the field's own caret, and
///   any grab region over the glyph line would swallow the second tap of a
///   double-tap (which must reach the field to escalate into a word
///   selection) — the exact regression this shape used to pin as a teardrop;
/// * the START handle covers its dot above the line (slop above/sides) plus
///   the stem column across the line box, with no slop below the line bottom
///   (the next line's glyphs belong to the field);
/// * the END handle mirrors it: the stem column from the line top (no slop
///   above — the line's own glyphs stay tappable) down over its dot with
///   slop below.
///
/// Grabbing an edge ON the line (the stem column) is what the reference does:
/// a drag starting there rides the handle with the loupe up; a drag on the
/// dot below drags without the loupe.
fn handle_shape(kind: HandleKind, radius: f32, line_height: f32) -> HandleShape {
    let slop = HANDLE_GRAB_SLOP.max(0.0);
    let line_height = line_height.max(1.0);
    let half_width = radius.max(HANDLE_STEM_WIDTH * 0.5);
    let (draw_top, draw_bottom) = match kind {
        HandleKind::SelectionStart => (-line_height - 2.0 * radius + HANDLE_DOT_LINE_OVERLAP, 0.0),
        HandleKind::SelectionEnd => (-line_height, 2.0 * radius - HANDLE_DOT_LINE_OVERLAP),
        HandleKind::Cursor => (0.0, 2.0 * radius - HANDLE_DOT_LINE_OVERLAP),
    };
    let (slop_above, slop_below) = match kind {
        HandleKind::SelectionStart => (slop, 0.0),
        HandleKind::SelectionEnd | HandleKind::Cursor => (0.0, slop),
    };
    let box_top = draw_top - slop_above;
    let box_bottom = draw_bottom + slop_below;
    let tip_in_box = Point {
        x: half_width + slop,
        y: -box_top,
    };
    let box_size = Size {
        width: 2.0 * half_width + 2.0 * slop,
        height: box_bottom - box_top,
    };
    let (line_top_local, line_bottom_local) = (tip_in_box.y - line_height, tip_in_box.y);
    let path_data = if kind == HandleKind::Cursor {
        let cy = line_bottom_local + radius - HANDLE_DOT_LINE_OVERLAP;
        format!(
            "M {x0} {cy} A {r} {r} 0 1 1 {x1} {cy} A {r} {r} 0 1 1 {x0} {cy} Z",
            x0 = tip_in_box.x - radius,
            x1 = tip_in_box.x + radius,
            r = radius,
        )
    } else {
        handle_path_data(
            kind,
            tip_in_box.x,
            line_top_local,
            line_bottom_local,
            radius,
        )
    };
    HandleShape {
        path_data,
        box_size,
        tip_in_box,
    }
}

#[cfg(test)]
pub(crate) fn handle_grab_rect(
    kind: HandleKind,
    tip: Point,
    radius: f32,
    line_height: f32,
) -> Rect {
    let shape = handle_shape(kind, radius, line_height);
    Rect {
        x: tip.x - shape.tip_in_box.x,
        y: tip.y - shape.tip_in_box.y,
        width: shape.box_size.width,
        height: shape.box_size.height,
    }
}

/// Draw-phase glide state for a handle: position/velocity of the drawn
/// lollipop trailing its true anchor, integrated on real time per redraw.
#[derive(Clone, Copy)]
struct GlideState {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    last_nanos: Option<u64>,
}

impl GlideState {
    // With no place yet: the first tip places it.
    fn unplaced() -> Self {
        Self::resting(Point::new(f32::NAN, f32::NAN))
    }

    // At rest at `at`.
    fn resting(at: Point) -> Self {
        Self {
            x: at.x,
            y: at.y,
            vx: 0.0,
            vy: 0.0,
            last_nanos: None,
        }
    }

    // The state a handle at `tip` glides from: this one, unless it has no
    // place yet or `tip` jumped farther than a glide covers.
    fn toward(self, tip: Point, line_height: f32) -> Self {
        let snap_distance = (line_height * 1.5).max(24.0);
        let jump = ((tip.x - self.x).powi(2) + (tip.y - self.y).powi(2)).sqrt();
        if !self.x.is_finite() || !self.y.is_finite() || jump > snap_distance {
            Self::resting(tip)
        } else {
            self
        }
    }

    // The state on the way to `tip` in the frame at `now_nanos`, and whether it
    // still moves.
    fn advanced(mut self, tip: Point, now_nanos: Option<u64>) -> (Self, bool) {
        let settled = self.x.is_finite()
            && (self.x - tip.x).abs() < 0.25
            && (self.y - tip.y).abs() < 0.25
            && self.vx.abs() < 2.0
            && self.vy.abs() < 2.0;
        if settled {
            return (Self::resting(tip), false);
        }
        let last = std::mem::replace(&mut self.last_nanos, now_nanos);
        let dt = match (now_nanos, last) {
            (Some(now), Some(last)) => (now.saturating_sub(last) as f32 / 1.0e9).min(0.05),
            _ => 0.0,
        };
        if dt > 0.0 && self.x.is_finite() {
            let omega = 40.0f32;
            let decay = (-omega * dt).exp();
            let sx = self.x - tip.x;
            let sy = self.y - tip.y;
            let cx = self.vx + omega * sx;
            let cy = self.vy + omega * sy;
            self.x = tip.x + (sx + cx * dt) * decay;
            self.y = tip.y + (sy + cy * dt) * decay;
            self.vx = (self.vx - omega * cx * dt) * decay;
            self.vy = (self.vy - omega * cy * dt) * decay;
        }
        (self, true)
    }

    // How far the drawn handle sits from `tip`, in the window `placed` maps
    // the field to.
    fn offset_from(self, tip: Point, placed: ProjectiveTransform) -> (f32, f32) {
        if !self.x.is_finite() {
            return (0.0, 0.0);
        }
        let drawn = placed.map_point(Point::new(self.x, self.y));
        let at = placed.map_point(tip);
        (drawn.x - at.x, drawn.y - at.y)
    }
}

/// A finger-draggable selection/cursor handle rendered in the overlay.
///
/// * `kind` — which lollipop to draw (cursor dot, selection start/end).
/// * `tip` — position of the text edge at the line BOTTOM (the
///   caret/selection endpoint) in the field's coordinates as the field is
///   now.
/// * `to_window` — maps the field's coordinates to the window where the
///   field is now. The handle reads `tip` and `to_window` as the scene places
///   it, so it moves in the frame that moves the field or scrolls its text.
/// * `shown` — whether the window point of the text edge is in sight. A
///   handle whose edge is out of sight, for example scrolled out of its
///   container or under the status bar, leaves the window until the edge
///   comes back or a drag of the handle holds it. A press that comes before
///   the frame without the handle goes to what lies under it.
/// * `line_height` — the line box the stem spans (up from `tip`).
/// * `radius` / `color` — dot radius and accent fill.
/// * `on_drag` — invoked with the current drag position (window space) on every
///   pointer down/move so the field can map it to a text offset and move the
///   caret / extend the selection.
/// * `on_drag_end` — invoked when the finger lifts, so the field can settle
///   (e.g. show the contextual menu).
/// * `on_long_press` — invoked once when the finger rests on the handle past the
///   long-press timeout without dragging it, so the field can (re)open the
///   contextual menu even when the selection range has not changed.
/// * `on_tap` — invoked when the finger lifts after a quick press that did not
///   drag the handle beyond `HANDLE_TAP_SLOP_PX` (and was not a long-press),
///   so the collapsed cursor handle can open its action popup.
#[expect(clippy::too_many_arguments, reason = "Compose's parameters")]
#[composable]
pub fn SelectionHandle(
    kind: HandleKind,
    tip: impl Fn() -> Point + 'static,
    to_window: impl Fn() -> ProjectiveTransform + 'static,
    shown: impl Fn(Point) -> bool + 'static,
    line_height: f32,
    radius: f32,
    color: Color,
    on_drag: impl Fn(Point) + 'static,
    on_drag_end: impl Fn() + 'static,
    on_long_press: impl Fn() + 'static,
    on_tap: impl Fn() + 'static,
) {
    render_selection_handle(
        HandleSpec {
            kind,
            line_height,
            radius,
            color,
        },
        HandleCallbacks {
            tip: Box::new(tip),
            to_window: Box::new(to_window),
            shown: Box::new(shown),
            on_drag: Rc::new(on_drag),
            on_drag_end: Rc::new(on_drag_end),
            on_long_press: Rc::new(on_long_press),
            on_tap: Rc::new(on_tap),
        },
    );
}

#[derive(Clone, Copy)]
struct HandleSpec {
    kind: HandleKind,
    line_height: f32,
    radius: f32,
    color: Color,
}

struct HandleCallbacks {
    tip: Box<dyn Fn() -> Point>,
    to_window: Box<dyn Fn() -> ProjectiveTransform>,
    shown: Box<dyn Fn(Point) -> bool>,
    on_drag: Rc<dyn Fn(Point)>,
    on_drag_end: Rc<dyn Fn()>,
    on_long_press: Rc<dyn Fn()>,
    on_tap: Rc<dyn Fn()>,
}

#[inline(never)]
fn render_selection_handle(spec: HandleSpec, callbacks: HandleCallbacks) {
    let HandleSpec {
        kind,
        line_height,
        radius,
        color,
    } = spec;
    let HandleCallbacks {
        tip,
        to_window,
        shown,
        on_drag,
        on_drag_end,
        on_long_press,
        on_tap,
    } = callbacks;
    let shape = handle_shape(kind, radius, line_height);
    let glide: Rc<Cell<GlideState>> =
        remember(|| Rc::new(Cell::new(GlideState::unplaced()))).with(Rc::clone);
    let runtime = with_current_composer(Composer::runtime_handle);
    let dragging: Rc<Cell<bool>> = remember(|| Rc::new(Cell::new(false))).with(Rc::clone);
    let glide_tip = tip();
    glide.set(glide.get().toward(glide_tip, line_height));
    // The glide runs in the field's coordinates, so the field moving moves
    // the handle at once and only the caret moving in the field glides.
    let placed = to_window();
    let tip_in_box = shape.tip_in_box;
    let glide_for_draw = Rc::clone(&glide);
    let path_data = shape.path_data;
    let box_size = shape.box_size;

    let held = Rc::clone(&dragging);
    let place: Rc<dyn Fn() -> Point> = Rc::new(move || {
        let at = to_window().map_point(tip());
        if !held.get() && !shown(at) {
            return OUT_OF_SIGHT;
        }
        Point::new((at.x - tip_in_box.x).round(), (at.y - tip_in_box.y).round())
    });
    // The gesture outlives a composition, and each one brings a new tip.
    let place_now = rememberUpdatedState(Rc::clone(&place));
    let takes_press: Rc<dyn Fn() -> bool> = Rc::new(move || (place_now.value())() != OUT_OF_SIGHT);
    let at = move || place();
    let on_drag: Rc<dyn Fn(Point)> = {
        let dragging = Rc::clone(&dragging);
        Rc::new(move |position| {
            dragging.set(true);
            on_drag(position);
        })
    };
    let on_drag_end: Rc<dyn Fn()> = Rc::new(move || {
        dragging.set(false);
        on_drag_end();
    });
    PopupFollowing(at, move || {
        let path_data = path_data.clone();
        let on_drag = Rc::clone(&on_drag);
        let on_drag_end = Rc::clone(&on_drag_end);
        let on_long_press = Rc::clone(&on_long_press);
        let on_tap = Rc::clone(&on_tap);
        let takes_press = Rc::clone(&takes_press);
        let glide_for_draw = Rc::clone(&glide_for_draw);
        let runtime = runtime.clone();
        Box(
            Modifier::empty()
                .size(box_size)
                .draw_behind(move |scope: &mut dyn DrawScope| {
                    if kind == HandleKind::Cursor {
                        if let Ok(path) = VectorPath::parse(&path_data) {
                            scope.draw_vector_path(&path, Brush::solid(color));
                        }
                        return;
                    }
                    let (state, moving) = glide_for_draw
                        .get()
                        .advanced(glide_tip, runtime.last_frame_time_nanos());
                    glide_for_draw.set(state);
                    if moving {
                        crate::request_current_draw_redraw();
                    }
                    let (dx, dy) = state.offset_from(glide_tip, placed);
                    if let Ok(path) = VectorPath::parse(&path_data) {
                        scope.draw_vector_path(&path.translated(dx, dy), Brush::solid(color));
                    }
                })
                .then(selection_handle_pointer_input(
                    kind,
                    Rc::clone(&takes_press),
                    Rc::clone(&on_drag),
                    Rc::clone(&on_drag_end),
                    Rc::clone(&on_long_press),
                    Rc::clone(&on_tap),
                )),
            BoxSpec::default(),
            || {},
        );
    });
}

/// Builds the pointer-input modifier that drives a selection handle: it reports
/// every drag position, the drag end (finger lift), and a long-press (finger
/// held in place past [`HANDLE_LONG_PRESS_TIMEOUT_MS`]). Shared by
/// [`SelectionHandle`] and exercised directly in tests so the gesture semantics
/// stay pinned without a full compose/layout/hit-test round-trip.
///
/// The gesture task is keyed by the handle `kind`. This is load-bearing: when a
/// field's selection collapses to a caret and then re-expands into a range, the
/// composition reuses the single cursor handle's positional slot for the range's
/// **start** handle. A constant key would keep the running gesture task (and the
/// `on_drag` closure it captured) from the previous frame, so the start handle
/// would still execute the *cursor* handle's caret-placement drag and COLLAPSE
/// the selection on grab — while the end handle (a fresh slot) worked fine, the
/// exact start-vs-end asymmetry users hit. Keying by `kind` restarts the task
/// with the correct `on_drag` when the slot's kind changes.
pub(crate) fn selection_handle_pointer_input(
    kind: HandleKind,
    takes_press: Rc<dyn Fn() -> bool>,
    on_drag: Rc<dyn Fn(Point)>,
    on_drag_end: Rc<dyn Fn()>,
    on_long_press: Rc<dyn Fn()>,
    on_tap: Rc<dyn Fn()>,
) -> Modifier {
    Modifier::empty().pointer_input(kind, move |scope: PointerInputScope| {
        let takes_press = Rc::clone(&takes_press);
        let on_drag = Rc::clone(&on_drag);
        let on_drag_end = Rc::clone(&on_drag_end);
        let on_long_press = Rc::clone(&on_long_press);
        let on_tap = Rc::clone(&on_tap);
        async move {
            scope
                .await_pointer_event_scope(|await_scope| async move {
                    let mut down_time: Option<PointerUptime> = None;
                    let mut down_pos = Point { x: 0.0, y: 0.0 };
                    let mut pressed = false;
                    let mut long_press_fired = false;
                    let mut dragged = false;
                    loop {
                        let event = await_scope.await_pointer_event().await;
                        match event.kind {
                            PointerEventKind::Down if !takes_press() => {}
                            PointerEventKind::Down => {
                                crate::selection_press::keep_selection();
                                down_time = Some(event.uptime());
                                down_pos = event.global_position;
                                pressed = true;
                                long_press_fired = false;
                                dragged = false;
                                on_drag(event.global_position);
                                event.consume();
                            }
                            PointerEventKind::Move => {
                                if !pressed {
                                    continue;
                                }
                                if moved_beyond(down_pos, event.global_position, HANDLE_TAP_SLOP_PX)
                                {
                                    dragged = true;
                                }
                                on_drag(event.global_position);
                                maybe_fire_long_press(
                                    &event,
                                    down_time,
                                    down_pos,
                                    &mut long_press_fired,
                                    &on_long_press,
                                );
                                event.consume();
                            }
                            PointerEventKind::Up => {
                                if !pressed {
                                    continue;
                                }
                                maybe_fire_long_press(
                                    &event,
                                    down_time,
                                    down_pos,
                                    &mut long_press_fired,
                                    &on_long_press,
                                );
                                if moved_beyond(down_pos, event.global_position, HANDLE_TAP_SLOP_PX)
                                {
                                    dragged = true;
                                }
                                pressed = false;
                                on_drag_end();
                                if !dragged && !long_press_fired {
                                    on_tap();
                                }
                                down_time = None;
                                event.consume();
                            }
                            PointerEventKind::Cancel => {
                                if pressed {
                                    pressed = false;
                                    on_drag_end();
                                }
                                down_time = None;
                                event.consume();
                            }
                            _ => {}
                        }
                    }
                })
                .await;
        }
    })
}

/// Whether `now` is more than `slop` px from `origin` (used to tell a tap from a
/// drag on a selection handle).
fn moved_beyond(origin: Point, now: Point, slop: f32) -> bool {
    let dx = now.x - origin.x;
    let dy = now.y - origin.y;
    dx * dx + dy * dy > slop * slop
}

/// Fires `on_long_press` at most once per press when the finger has rested on
/// the handle for at least [`HANDLE_LONG_PRESS_TIMEOUT_MS`] without moving more
/// than [`HANDLE_LONG_PRESS_SLOP_PX`] from where it went down (i.e. a hold, not
/// a drag).
fn maybe_fire_long_press(
    event: &PointerEvent,
    down_time: Option<PointerUptime>,
    down_pos: Point,
    long_press_fired: &mut bool,
    on_long_press: &Rc<dyn Fn()>,
) {
    if *long_press_fired {
        return;
    }
    let Some(held_ms) = down_time.and_then(|down| event.uptime().millis_since(down)) else {
        return;
    };
    if is_handle_long_press(held_ms, down_pos, event.global_position) {
        *long_press_fired = true;
        on_long_press();
    }
}

/// Pure predicate for a handle long-press: held long enough and moved little
/// enough to be a rest rather than a drag.
pub(crate) fn is_handle_long_press(held_ms: i64, down_pos: Point, now_pos: Point) -> bool {
    let moved = (now_pos - down_pos).distance();
    held_ms >= HANDLE_LONG_PRESS_TIMEOUT_MS && moved <= HANDLE_LONG_PRESS_SLOP_PX
}

#[cfg(test)]
#[path = "tests/selection_handle_tests.rs"]
mod tests;
