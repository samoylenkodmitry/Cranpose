//! What a service hears of single controls, besides the one event that says
//! the window changed: the control that took focus, the content that moved,
//! the pane that opened or closed.

use crate::accessibility::{AccessibilityElement, AccessibilitySnapshot, Replaced};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ReaderEvent {
    Focused,
    // Where the content stands and how far it goes, across and down. A lazy
    // list counts its items.
    Scrolled { at: [i32; 2], end: [i32; 2] },
    PaneTitle(String),
    PaneDisappeared(String),
    PaneAppeared(String),
}

// The events of `now` with the ids of their controls, in Compose's order: the
// changes of single controls, the panes that went, the panes that came.
pub(crate) fn events_since(
    before: &Replaced,
    now: &AccessibilitySnapshot,
) -> Vec<(i32, ReaderEvent)> {
    let mut events = Vec::new();
    let mut appeared = Vec::new();
    for ((element, id), was) in now.elements.iter().zip(&now.ids).zip(&before.was) {
        let was = was.map(|old| &before.elements[old]);
        if element.focused && !was.is_some_and(|was| was.focused) {
            events.push((*id, ReaderEvent::Focused));
        }
        if let Some(scrolled) = was.and_then(|was| scrolled(was, element)) {
            events.push((*id, scrolled));
        }
        match (was.and_then(pane_title), pane_title(element)) {
            (None, Some(title)) => {
                appeared.push((*id, ReaderEvent::PaneAppeared(title.to_owned())));
            }
            (Some(was), Some(title)) if was != title => {
                events.push((*id, ReaderEvent::PaneTitle(title.to_owned())));
            }
            _ => {}
        }
    }
    for (old, (element, id)) in before.elements.iter().zip(&before.ids).enumerate() {
        let Some(title) = pane_title(element) else {
            continue;
        };
        let index = before.was.iter().position(|was| *was == Some(old));
        if index.is_none_or(|index| pane_title(&now.elements[index]).is_none()) {
            events.push((*id, ReaderEvent::PaneDisappeared(title.to_owned())));
        }
    }
    events.append(&mut appeared);
    events
}

fn pane_title(element: &AccessibilityElement) -> Option<&str> {
    element
        .details()
        .pane_title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
}

fn scrolled(was: &AccessibilityElement, now: &AccessibilityElement) -> Option<ReaderEvent> {
    let axes = |element: &AccessibilityElement| {
        let details = element.details();
        [details.horizontal_scroll, details.vertical_scroll]
    };
    let places = |axes: [Option<cranpose_ui::ScrollAxisRange>; 2]| {
        axes.map(|axis| axis.map_or(0, |range| range.value as i32))
    };
    let now = axes(now);
    let at = places(now);
    (at != places(axes(was))).then(|| ReaderEvent::Scrolled {
        at,
        end: now.map(|axis| axis.map_or(0, |range| range.max_value as i32)),
    })
}

#[cfg(all(test, feature = "renderer-wgpu"))]
#[path = "tests/reader_events_tests.rs"]
mod tests;
