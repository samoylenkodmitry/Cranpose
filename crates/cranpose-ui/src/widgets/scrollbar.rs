//! An explicit scrollbar: a track, a thumb that reports the scroll position,
//! and a thumb the user can drag.
//!
//! A scroll indicator that only reports is half a scrollbar. On a desktop, and
//! on any platform driven by a mouse, the bar is also a control: grabbing the
//! thumb and pulling it is how a long document is crossed, and a bar that
//! cannot be grabbed sends the user back to the wheel for every long jump.
//!
//! The thumb geometry is [`crate::scrollbar`], shared with the curved indicator
//! a round watch draws, so both answer "how long is the thumb and where does it
//! sit" the same way. Pressing on the track jumps to that position, and dragging
//! tracks the pointer directly for both [`ScrollState`] and [`LazyListState`].

use cranpose_core::{NodeId, rememberMutableStateOf, rememberUpdatedState};
use cranpose_foundation::{
    PointerEventKind, PointerId,
    lazy::{LazyListLayoutInfo, LazyListState},
};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, DrawScope, Point, Rect, Size, whole};
use cranpose_ui_layout::Axis;

use crate::{
    composable,
    modifier::Modifier,
    scroll::{ScrollMetrics, ScrollState},
    scrollbar::{ThumbBounds, ThumbGeometry, content_delta_for_thumb_drag, thumb_geometry},
    widgets::{Box, BoxSpec, Canvas},
};

/// Scroll container tracked and driven by a [`Scrollbar`].
#[derive(Clone, PartialEq)]
pub enum ScrollbarAdapter {
    /// A continuous scroll container backed by [`ScrollState`].
    Scroll(ScrollState),
    /// A virtualized list backed by [`LazyListState`], including `reverse_layout`.
    LazyList(LazyListState),
}

impl From<ScrollState> for ScrollbarAdapter {
    fn from(state: ScrollState) -> Self {
        Self::Scroll(state)
    }
}

impl From<LazyListState> for ScrollbarAdapter {
    fn from(state: LazyListState) -> Self {
        Self::LazyList(state)
    }
}

const LAZY_DIRECT_DRAG_LIMIT: f32 = 1500.0;

struct LazyScrollSnapshot {
    metrics: ScrollMetrics,
    reverse_layout: bool,
    total_items: usize,
    pitch: f32,
}

fn lazy_scroll_snapshot(info: &LazyListLayoutInfo) -> LazyScrollSnapshot {
    let viewport = if info.viewport_size.is_finite() {
        info.viewport_size.max(0.0)
    } else {
        0.0
    };
    if info.total_items_count == 0
        || info.visible_items_info.is_empty()
        || info.is_infinite_viewport
        || viewport <= 0.0
    {
        return LazyScrollSnapshot {
            metrics: ScrollMetrics {
                offset: 0.0,
                max_offset: 0.0,
                viewport_extent: viewport,
            },
            reverse_layout: info.reverse_layout,
            total_items: info.total_items_count,
            pitch: 1.0,
        };
    }

    let first = &info.visible_items_info[0];
    let last = &info.visible_items_info[info.visible_items_info.len() - 1];
    let visible_sum: f32 = info
        .visible_items_info
        .iter()
        .map(|item| item.size.max(0.0))
        .sum();
    let avg_size = if visible_sum > 0.0 {
        visible_sum / info.visible_items_info.len() as f32
    } else {
        1.0
    };
    let spacing = info.main_axis_item_spacing.max(0.0);
    let pitch = (avg_size + spacing).max(1.0);
    let before_items = first.index as f32 * pitch;
    let remaining_items = info
        .total_items_count
        .saturating_sub(last.index.saturating_add(1)) as f32
        * pitch;
    let content_start = first.offset - before_items - info.before_content_padding;
    let content_end = last.offset + last.size + remaining_items + info.after_content_padding;
    let content = (content_end - content_start).max(0.0);
    let max_offset = (content - viewport).max(0.0);
    let offset = (info.viewport_start_offset - content_start).clamp(0.0, max_offset);

    LazyScrollSnapshot {
        metrics: ScrollMetrics {
            offset,
            max_offset,
            viewport_extent: viewport,
        },
        reverse_layout: info.reverse_layout,
        total_items: info.total_items_count,
        pitch,
    }
}

fn adapter_thumb(
    adapter: &ScrollbarAdapter,
    bounds: ThumbBounds,
    reactive: bool,
) -> Option<(ThumbGeometry, ScrollMetrics, bool)> {
    match adapter {
        ScrollbarAdapter::Scroll(state) => {
            let metrics = state.metrics();
            let geometry = metrics.thumb(bounds)?;
            Some((geometry, metrics, false))
        }
        ScrollbarAdapter::LazyList(state) => {
            let snap = if reactive {
                state.with_layout_info(lazy_scroll_snapshot)?
            } else {
                state.with_layout_info_non_reactive(lazy_scroll_snapshot)?
            };
            let visual_offset = if snap.reverse_layout {
                snap.metrics.max_offset - snap.metrics.offset
            } else {
                snap.metrics.offset
            };
            let geometry = thumb_geometry(
                snap.metrics.content_extent(),
                snap.metrics.viewport_extent,
                visual_offset,
                bounds,
            )?;
            Some((geometry, snap.metrics, snap.reverse_layout))
        }
    }
}

fn scroll_to_visual_progress(adapter: &ScrollbarAdapter, visual_progress: f32) {
    let visual_progress = if visual_progress.is_finite() {
        visual_progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    match adapter {
        ScrollbarAdapter::Scroll(state) => {
            let metrics = state.metrics();
            if metrics.max_offset > 0.0 {
                state.scroll_to(visual_progress * metrics.max_offset);
            }
        }
        ScrollbarAdapter::LazyList(state) => {
            let Some(snap) = state.with_layout_info_non_reactive(lazy_scroll_snapshot) else {
                return;
            };
            if snap.total_items == 0 || snap.metrics.max_offset <= 0.0 {
                return;
            }
            let forward_progress = if snap.reverse_layout {
                1.0 - visual_progress
            } else {
                visual_progress
            };
            if forward_progress <= 0.001 {
                state.scroll_to_item(0, 0.0);
                return;
            }
            let target_px = forward_progress * snap.metrics.max_offset;
            let index = usize::try_from(whole::to_i32(target_px / snap.pitch))
                .unwrap_or(0)
                .min(snap.total_items - 1);
            let remainder = (target_px - index as f32 * snap.pitch).max(0.0);
            state.scroll_to_item(index, remainder);
            if forward_progress >= 0.999 {
                state.dispatch_scroll_delta(-snap.metrics.viewport_extent.max(1.0));
            }
        }
    }
}

// Moves the thumb by `delta` and returns the part of it past an end of the
// track. The next move of the drag takes that part back first, so the pointer
// finds the thumb where it held it.
fn drag_adapter_by(adapter: &ScrollbarAdapter, delta: f32, track: f32, bounds: ThumbBounds) -> f32 {
    let Some((geometry, metrics, reverse_layout)) = adapter_thumb(adapter, bounds, false) else {
        return 0.0;
    };
    let travel = (track * (1.0 - geometry.length)).max(0.0);
    let start = geometry.offset * track;
    let target = (start + delta).clamp(0.0, travel);
    let past_end = start + delta - target;
    let scroll = content_delta_for_thumb_drag(target - start, track, geometry, metrics.max_offset);
    if scroll == 0.0 {
        return past_end;
    }
    match adapter {
        ScrollbarAdapter::Scroll(state) => {
            state.dispatch_raw_delta(scroll);
        }
        ScrollbarAdapter::LazyList(state) => {
            if scroll.abs() > LAZY_DIRECT_DRAG_LIMIT {
                scroll_to_visual_progress(adapter, target / travel);
            } else {
                let lazy_delta = if reverse_layout { scroll } else { -scroll };
                state.dispatch_scroll_delta(lazy_delta);
            }
        }
    }
    past_end
}

fn along(size: Size, axis: Axis) -> f32 {
    if axis.is_vertical() {
        size.height
    } else {
        size.width
    }
}

fn axis_coord(point: Point, axis: Axis) -> f32 {
    if axis.is_vertical() { point.y } else { point.x }
}

/// How wide a bar is across its short axis.
pub const DEFAULT_SCROLLBAR_THICKNESS: f32 = 8.0;
/// How short the thumb may get, in logical pixels.
///
/// A thumb proportional to a very long document shrinks to a sliver nobody can
/// hit; a floor in pixels is what keeps it grabbable, and a floor as a fraction
/// of the track — which is what a watch's indicator uses — would make the bar
/// lie about how much content there is on short lists.
pub const DEFAULT_MIN_THUMB_EXTENT: f32 = 24.0;

/// The colours a [`Scrollbar`] paints with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarColors {
    /// The rail behind the thumb. Fully transparent hides it.
    pub track: Color,
    /// The thumb at rest.
    pub thumb: Color,
    /// The thumb while it is being dragged.
    pub dragged_thumb: Color,
}

impl ScrollbarColors {
    /// The thumb colour for the current interaction.
    pub fn thumb_for(self, dragging: bool) -> Color {
        if dragging {
            self.dragged_thumb
        } else {
            self.thumb
        }
    }
}

impl Default for ScrollbarColors {
    fn default() -> Self {
        Self {
            track: Color(0.0, 0.0, 0.0, 0.06),
            thumb: Color(0.0, 0.0, 0.0, 0.32),
            dragged_thumb: Color(0.0, 0.0, 0.0, 0.56),
        }
    }
}

/// How a [`Scrollbar`] is drawn and how short its thumb may get.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarSpec {
    /// Width across the short axis.
    pub thickness: f32,
    /// The shortest the thumb may get, in logical pixels.
    pub min_thumb_extent: f32,
    /// Corner radius of the track and the thumb. Defaults to a full pill.
    pub corner_radius: Option<f32>,
    /// Colors of the track and the thumb.
    pub colors: ScrollbarColors,
    /// Whether the bar disappears entirely when the content fits.
    ///
    /// A bar left visible over content that cannot scroll invites a drag that
    /// does nothing.
    pub hide_when_content_fits: bool,
}

impl ScrollbarSpec {
    /// Sets the width across the short axis, in logical pixels. Negative values count as zero.
    pub fn thickness(mut self, thickness: f32) -> Self {
        self.thickness = thickness.max(0.0);
        self
    }

    /// Sets the shortest the thumb may get, in logical pixels. Negative values count as zero.
    pub fn min_thumb_extent(mut self, extent: f32) -> Self {
        self.min_thumb_extent = extent.max(0.0);
        self
    }

    /// Sets the corner radius of the track and the thumb, in logical pixels. Negative values count
    /// as zero.
    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.corner_radius = Some(radius.max(0.0));
        self
    }

    /// Sets the colors of the track and the thumb.
    pub fn colors(mut self, colors: ScrollbarColors) -> Self {
        self.colors = colors;
        self
    }

    /// Sets whether the bar disappears when the content fits.
    pub fn hide_when_content_fits(mut self, hide: bool) -> Self {
        self.hide_when_content_fits = hide;
        self
    }

    /// The corner radius to paint with on a bar of this thickness: a full pill
    /// unless the caller asked for something squarer.
    pub fn resolved_corner_radius(&self, thickness: f32) -> f32 {
        self.corner_radius.unwrap_or(thickness * 0.5).max(0.0)
    }

    /// How short the thumb may get on a track of `track`, as a fraction.
    pub fn thumb_bounds(&self, track: f32) -> ThumbBounds {
        ThumbBounds::at_least(self.min_thumb_extent, track)
    }
}

impl Default for ScrollbarSpec {
    fn default() -> Self {
        Self {
            thickness: DEFAULT_SCROLLBAR_THICKNESS,
            min_thumb_extent: DEFAULT_MIN_THUMB_EXTENT,
            corner_radius: None,
            colors: ScrollbarColors::default(),
            hide_when_content_fits: true,
        }
    }
}

/// A vertical scrollbar for `state` ([`ScrollState`] or [`LazyListState`]),
/// drawn down the space the modifier gives it.
///
/// Place it beside or over the scrolling content — a `Box` with the bar aligned
/// to the end edge is the ordinary arrangement.
#[composable]
pub fn VerticalScrollbar<S: Into<ScrollbarAdapter> + Clone + PartialEq + 'static>(
    modifier: Modifier,
    state: S,
) -> NodeId {
    Scrollbar(modifier, state, Axis::Vertical, ScrollbarSpec::default())
}

/// A horizontal scrollbar for `state` ([`ScrollState`] or [`LazyListState`]).
#[composable]
pub fn HorizontalScrollbar<S: Into<ScrollbarAdapter> + Clone + PartialEq + 'static>(
    modifier: Modifier,
    state: S,
) -> NodeId {
    Scrollbar(modifier, state, Axis::Horizontal, ScrollbarSpec::default())
}

/// A scrollbar along `axis`, drawn and bounded by `spec`, for either a
/// [`ScrollState`] or a [`LazyListState`].
#[composable]
pub fn Scrollbar<S: Into<ScrollbarAdapter> + Clone + PartialEq + 'static>(
    modifier: Modifier,
    state: S,
    axis: Axis,
    spec: ScrollbarSpec,
) -> NodeId {
    let adapter = state.into();
    let dragging = rememberMutableStateOf(|| false);
    let current_adapter = rememberUpdatedState(adapter.clone());
    let current_spec = rememberUpdatedState(spec);

    Box(modifier, BoxSpec::default(), move || {
        let draw_adapter = adapter.clone();
        Canvas(
            Modifier::empty().fill_max_size().pointer_input(
                axis,
                move |pointer_scope| async move {
                    pointer_scope
                        .await_pointer_event_scope(|await_scope| async move {
                            let mut active_pointer: Option<PointerId> = None;
                            let mut last_pos = 0.0_f32;
                            let mut past_end = 0.0_f32;
                            loop {
                                let event = await_scope.await_pointer_event().await;
                                // Read at each event, as a drag outlives a new length of the track.
                                let track = along(await_scope.size(), axis);
                                match event.kind {
                                    PointerEventKind::Down if active_pointer.is_none() => {
                                        let current = current_adapter.value();
                                        let bounds = current_spec.value().thumb_bounds(track);
                                        let Some((geometry, _, _)) =
                                            adapter_thumb(&current, bounds, false)
                                        else {
                                            continue;
                                        };
                                        let pos = axis_coord(event.position, axis);
                                        let thumb_start = geometry.offset * track;
                                        let thumb_extent = geometry.length * track;
                                        let travel = track - thumb_extent;
                                        if (pos < thumb_start || pos > thumb_start + thumb_extent)
                                            && travel > 0.0
                                        {
                                            let target = ((pos - thumb_extent * 0.5) / travel)
                                                .clamp(0.0, 1.0);
                                            scroll_to_visual_progress(&current, target);
                                        }
                                        active_pointer = Some(event.id);
                                        last_pos = pos;
                                        past_end = 0.0;
                                        dragging.set(true);
                                        event.consume();
                                    }
                                    PointerEventKind::Move if active_pointer == Some(event.id) => {
                                        let pos = axis_coord(event.position, axis);
                                        let delta = pos - last_pos;
                                        last_pos = pos;
                                        if delta != 0.0 {
                                            let current = current_adapter.value();
                                            let bounds = current_spec.value().thumb_bounds(track);
                                            past_end = drag_adapter_by(
                                                &current,
                                                past_end + delta,
                                                track,
                                                bounds,
                                            );
                                        }
                                        event.consume();
                                    }
                                    PointerEventKind::Up | PointerEventKind::Cancel
                                        if active_pointer == Some(event.id) =>
                                    {
                                        active_pointer = None;
                                        dragging.set(false);
                                        event.consume();
                                    }
                                    _ => {}
                                }
                            }
                        })
                        .await;
                },
            ),
            move |scope: &mut dyn DrawScope| {
                draw_scrollbar(scope, draw_adapter.clone(), axis, spec, dragging.value());
            },
        );
    })
}

/// Draws a scrollbar into a scope whose bounds are the whole bar.
///
/// Split out from the composable so the picture can be asserted against a bare
/// draw scope, and so an application still drawing its own chrome can use it.
pub fn draw_scrollbar<S: Into<ScrollbarAdapter>>(
    scope: &mut dyn DrawScope,
    state: S,
    axis: Axis,
    spec: ScrollbarSpec,
    dragging: bool,
) {
    let size = scope.size();
    let track = along(size, axis);
    let cross = if axis.is_vertical() {
        size.width
    } else {
        size.height
    };
    if track <= 0.0 || cross <= 0.0 {
        return;
    }

    let adapter = state.into();
    let geometry = adapter_thumb(&adapter, spec.thumb_bounds(track), true).map(|(g, _, _)| g);
    if geometry.is_none() && spec.hide_when_content_fits {
        return;
    }

    // Paint the bar at `spec.thickness` aligned to the trailing edge so callers
    // can give the scrollbar a wider touch/pointer hit target without inflating
    // the painted bar.
    let base_thickness = if spec.thickness > 0.0 {
        spec.thickness.min(cross)
    } else {
        cross
    };
    let thickness = if dragging {
        (base_thickness * 1.25).min(cross)
    } else {
        base_thickness
    };
    let cross_offset = (cross - thickness).max(0.0);
    let track_cross_offset = (cross - base_thickness).max(0.0);

    let track_radii = CornerRadii::uniform(spec.resolved_corner_radius(base_thickness));
    if spec.colors.track.3 > 0.0 {
        let track_rect = if axis.is_vertical() {
            Rect::from_origin_size(
                Point::new(track_cross_offset, 0.0),
                Size::new(base_thickness, track),
            )
        } else {
            Rect::from_origin_size(
                Point::new(0.0, track_cross_offset),
                Size::new(track, base_thickness),
            )
        };
        scope.draw_round_rect_at(track_rect, Brush::Solid(spec.colors.track), track_radii);
    }

    let Some(geometry) = geometry else {
        return;
    };
    let thumb_extent = (geometry.length * track).max(0.0);
    let thumb_offset = (geometry.offset * track).max(0.0);
    if thumb_extent <= 0.0 {
        return;
    }
    let thumb_radii = CornerRadii::uniform(spec.resolved_corner_radius(thickness));
    let rect = if axis.is_vertical() {
        Rect::from_origin_size(
            Point::new(cross_offset, thumb_offset),
            Size::new(thickness, thumb_extent),
        )
    } else {
        Rect::from_origin_size(
            Point::new(thumb_offset, cross_offset),
            Size::new(thumb_extent, thickness),
        )
    };
    scope.draw_round_rect_at(
        rect,
        Brush::Solid(spec.colors.thumb_for(dragging)),
        thumb_radii,
    );
}

#[cfg(test)]
#[path = "tests/scrollbar_tests.rs"]
mod tests;
