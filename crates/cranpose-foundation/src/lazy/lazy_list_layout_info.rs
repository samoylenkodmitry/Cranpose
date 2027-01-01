// What a measure pass of a lazy list leaves for its readers.

/// Information about the currently visible items in a lazy list.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct LazyListLayoutInfo {
    /// Information about each visible item.
    pub visible_items_info: Vec<LazyListItemInfo>,

    /// Total number of items in the list.
    pub total_items_count: usize,

    /// Raw viewport size reported by parent constraints (before infinite fallback).
    pub raw_viewport_size: f32,

    /// Whether the viewport was treated as infinite/unbounded.
    pub is_infinite_viewport: bool,

    /// Size of the viewport in the main axis.
    pub viewport_size: f32,

    /// Where the viewport starts from the start padding's edge: Compose's `viewportStartOffset`.
    pub viewport_start_offset: f32,

    /// Where the viewport ends from the start padding's edge: Compose's `viewportEndOffset`.
    pub viewport_end_offset: f32,

    /// Content padding before the first item.
    pub before_content_padding: f32,

    /// Content padding after the last item.
    pub after_content_padding: f32,

    /// The space between two items — Compose's `mainAxisItemSpacing`.
    pub main_axis_item_spacing: f32,

    /// Continuous main-axis visual offset used to snap translated lazy-list content.
    pub snap_anchor_offset: f32,

    /// Whether item offsets are placed from the end edge of the viewport.
    pub reverse_layout: bool,

    /// Whether item offsets are placed from the bottom or the right edge of
    /// the viewport, as in a `reverse_layout` and in a row of a right-to-left
    /// layout.
    pub reverse_scrolling: bool,
}

/// Information about a single visible item in a lazy list.
#[derive(Clone, Debug, PartialEq)]
pub struct LazyListItemInfo {
    /// Index of the item in the data source.
    pub index: usize,

    /// Key of the item.
    pub key: u64,

    /// Offset of the item from the start padding's edge, negative in it.
    pub offset: f32,

    /// Size of the item in the main axis.
    pub size: f32,
}

pub(super) fn continuous_snap_anchor_offset(
    previous: &LazyListLayoutInfo,
    current: &LazyListLayoutInfo,
) -> f32 {
    let Some(first_current) = current.visible_items_info.first() else {
        return 0.0;
    };

    for current_item in &current.visible_items_info {
        if let Some(previous_item) = previous
            .visible_items_info
            .iter()
            .find(|item| item.key == current_item.key)
        {
            let previous_offset = snap_anchor_item_offset(previous, previous_item);
            let current_offset = snap_anchor_item_offset(current, current_item);
            return previous.snap_anchor_offset + current_offset - previous_offset;
        }
    }

    snap_anchor_item_offset(current, first_current)
}

fn snap_anchor_item_offset(info: &LazyListLayoutInfo, item: &LazyListItemInfo) -> f32 {
    if info.reverse_scrolling {
        info.viewport_size + info.viewport_start_offset - item.offset - item.size
    } else {
        item.offset - info.viewport_start_offset
    }
}
