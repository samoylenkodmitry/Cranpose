//! Animated scrolling of lazy lists, and of the grids and pagers built on
//! them, and of scrolling columns: Compose's `animateScrollBy`,
//! `animateScrollToItem` and `ScrollState.animateScrollTo`.

use cranpose_foundation::{ScrollId, lazy::LazyListState};

use crate::{
    fling_animation::{SettleAnimation, SpringParams},
    scroll::ScrollState,
};

/// Scrolls a lazy list with a spring. A press on the list, or another
/// animation, stops it where it is.
pub trait AnimateScroll {
    /// Scrolls `distance` logical pixels, positive toward the end.
    fn animate_scroll_by(&self, distance: f32);

    /// Scrolls until item `index` starts `offset` past the start of the
    /// viewport, as [`LazyListState::scroll_to_item`] would place it.
    fn animate_scroll_to_item(&self, index: usize, offset: f32);
}

// A scroll state that a spring moves. It keeps one running scroll, which the
// spring takes.
trait SpringTarget: Copy + 'static {
    // Where a spring that ends on its own puts the state, so that it rests
    // exactly there.
    type Landing: Copy + 'static;

    // The longest way that no pixel shows, zero before the first measure.
    fn half_pixel(self) -> f32;

    // Moves the content by `delta` toward the end. Returns how far it moved.
    fn move_by(self, delta: f32) -> f32;

    // How far the content stands from `landing` now, positive toward the end.
    // `None` once the slot that held the state was released.
    fn way_to(self, landing: Self::Landing) -> Option<f32>;

    fn land(self, landing: Self::Landing);

    // `None` once the slot that held the state was released.
    fn start_run(self, stop: impl FnOnce() + 'static) -> Option<ScrollId>;

    fn end_run(self, id: ScrollId);
}

impl SpringTarget for LazyListState {
    type Landing = (usize, f32);

    fn half_pixel(self) -> f32 {
        Self::half_pixel(&self)
    }

    fn move_by(self, delta: f32) -> f32 {
        -self.dispatch_scroll_delta(-delta)
    }

    fn way_to(self, (index, offset): (usize, f32)) -> Option<f32> {
        Some(distance_to_item(&self, index)? + offset + self.peek_scroll_delta())
    }

    fn land(self, (index, offset): (usize, f32)) {
        self.scroll_to_item(index, offset);
    }

    fn start_run(self, stop: impl FnOnce() + 'static) -> Option<ScrollId> {
        self.start_scroll_animation(stop)
    }

    fn end_run(self, id: ScrollId) {
        self.end_scroll_animation(id);
    }
}

impl SpringTarget for ScrollState {
    type Landing = f32;

    fn half_pixel(self) -> f32 {
        Self::half_pixel(&self)
    }

    fn move_by(self, delta: f32) -> f32 {
        self.dispatch_raw_delta(delta)
    }

    fn way_to(self, value: f32) -> Option<f32> {
        Self::way_to(&self, value)
    }

    fn land(self, value: f32) {
        self.scroll_to(value);
    }

    fn start_run(self, stop: impl FnOnce() + 'static) -> Option<ScrollId> {
        self.start_scroll_animation(stop)
    }

    fn end_run(self, id: ScrollId) {
        self.end_scroll_animation(id);
    }
}

impl AnimateScroll for LazyListState {
    fn animate_scroll_by(&self, distance: f32) {
        animate(*self, Goal::By(distance));
    }

    fn animate_scroll_to_item(&self, index: usize, offset: f32) {
        animate(*self, Goal::Landing((index, offset)));
    }
}

// Springs `state` to `value`, which lies within its range.
pub(crate) fn animate_scroll_state_to(state: ScrollState, value: f32) {
    animate(state, Goal::Landing(value));
}

// How far item `index` starts past where `scroll_to_item(index, 0)` puts it,
// as the last measure left the list. The items in view tell the distance to
// one out of view. It is never shorter than the way to the end of the view.
fn distance_to_item(state: &LazyListState, index: usize) -> Option<f32> {
    state.with_layout_info_non_reactive(|info| {
        let first = state.first_visible_item_index_non_reactive();
        let start = -state.first_visible_item_scroll_offset_non_reactive();
        let items = &info.visible_items_info;
        if let Some(item) = items.iter().find(|item| item.index == index) {
            return item.offset;
        }
        let Some(last) = items.iter().map(|item| item.index).max() else {
            // No measure has run.
            return start + (index as f32 - first as f32) * state.average_item_size();
        };
        let end = items
            .iter()
            .fold(start, |end, item| end.max(item.offset + item.size))
            + info.main_axis_item_spacing;
        let stride = (end - start) / items.len() as f32;
        if index > last {
            end + (index - last - 1) as f32 * stride
        } else {
            start + (index as f32 - first as f32) * stride
        }
    })
}

// Where a spring takes a state.
#[derive(Clone, Copy)]
enum Goal<L> {
    By(f32),
    Landing(L),
}

// Springs `state` to `goal`. A landing keeps its exact place when the
// animation ends on its own.
fn animate<S: SpringTarget>(state: S, goal: Goal<S::Landing>) {
    let (distance, landing) = match goal {
        Goal::By(distance) => (distance, None),
        Goal::Landing(landing) => (state.way_to(landing).unwrap_or(0.0), Some(landing)),
    };
    let Some(runtime) = cranpose_core::current_runtime_handle() else {
        match landing {
            Some(landing) => state.land(landing),
            None => {
                state.move_by(distance);
            }
        }
        return;
    };
    // This spring does not pass its target, so the frame that comes as close
    // as no pixel shows goes to the end.
    let settle =
        SettleAnimation::new(runtime, SpringParams::SCROLL_TO).resting_within(state.half_pixel());
    let stop = settle.clone();
    let id = state.start_run(move || stop.cancel());
    let spring = settle.clone();
    settle.start_settle(
        0.0,
        0.0,
        distance,
        move |delta| {
            // The way to an item out of view is an estimate, which gets better
            // as the list comes closer: the spring aims anew on each frame and
            // keeps its speed. One that a long estimate took past its item
            // does not swing back. It ends, and the state lands.
            if let Some(way) = landing.and_then(|landing| state.way_to(landing)) {
                if way * distance < 0.0 {
                    return 0.0;
                }
                spring.aim(way - delta);
            }
            state.move_by(delta)
        },
        move |_| {
            if let Some(id) = id {
                state.end_run(id);
            }
            if let Some(landing) = landing {
                state.land(landing);
            }
        },
    );
}
