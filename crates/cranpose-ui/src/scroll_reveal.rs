//! Scrolls the containers round a node until it shows, a layout pass at a time.

use cranpose_core::{ApplierHandle, MemoryApplier, NodeId, run_in_mutable_snapshot};
use cranpose_foundation::{ScrollAxisRange, SemanticsScrollBy};

/// The app whose containers scroll to show something: its windows and their
/// layout.
pub trait RevealHost {
    /// How many windows the app has.
    fn window_count(&self) -> usize;

    /// The root node of the window `index` and the height of its viewport in
    /// logical pixels, or `None` before its first layout.
    fn window(&self, index: usize) -> Option<(NodeId, f32)>;

    /// The nodes of all windows.
    fn applier(&self) -> ApplierHandle<MemoryApplier>;

    /// Lays out what changed since the last pass.
    fn lay_out(&mut self);
}

impl<H: RevealHost + ?Sized> RevealHost for &mut H {
    fn window_count(&self) -> usize {
        (**self).window_count()
    }

    fn window(&self, index: usize) -> Option<(NodeId, f32)> {
        (**self).window(index)
    }

    fn applier(&self) -> ApplierHandle<MemoryApplier> {
        (**self).applier()
    }

    fn lay_out(&mut self) {
        (**self).lay_out();
    }
}

/// A scroll of one container.
pub struct ScrollRequest {
    /// The container's semantics action that scrolls it.
    pub action: SemanticsScrollBy,
    /// The horizontal distance in layout pixels.
    pub dx: f32,
    /// The vertical distance in layout pixels.
    pub dy: f32,
}

/// Scrolls by what `request` asks for, one layout pass after another, while
/// that gets less. Returns whether anything moved.
pub fn scroll_while_nearer<H: RevealHost + ?Sized>(
    host: &mut H,
    mut request: impl FnMut(&mut H) -> Option<ScrollRequest>,
) -> bool {
    let mut moved = false;
    let mut left = f32::INFINITY;
    while let Some(ScrollRequest { action, dx, dy }) = request(host) {
        let distance = dx.abs() + dy.abs();
        if distance >= left {
            break;
        }
        left = distance;
        if !run_in_mutable_snapshot(|| action.invoke(dx, dy)).unwrap_or(false) {
            break;
        }
        moved = true;
        host.lay_out();
    }
    moved
}

/// How far a container scrolls along one axis to show what lies `size` long at
/// `start`: 0 for what shows already, and for an axis without a `range`.
pub fn axis_delta(
    start: f32,
    size: f32,
    viewport_start: f32,
    viewport_size: f32,
    range: Option<ScrollAxisRange>,
) -> f32 {
    let Some(range) = range else { return 0.0 };
    if ![start, size, viewport_start, viewport_size]
        .iter()
        .all(|value| value.is_finite())
        || size <= 0.0
        || viewport_size <= 0.0
    {
        return 0.0;
    }
    let inset_start = range.content_padding_start.max(0.0);
    let inset_end = range.content_padding_end.max(0.0);
    let (viewport_start, viewport_size) = if viewport_size - inset_start - inset_end >= size {
        (
            viewport_start + inset_start,
            viewport_size - inset_start - inset_end,
        )
    } else {
        (viewport_start, viewport_size)
    };
    let delta = range.bring_into_view_spec.calculate_scroll_distance(
        start - viewport_start,
        size,
        viewport_size,
    );
    let delta = if range.reverse { -delta } else { delta };
    if (delta > 0.0 && range.can_scroll_forward()) || (delta < 0.0 && range.can_scroll_backward()) {
        delta
    } else {
        0.0
    }
}
