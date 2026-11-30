//! The still wall in zgui (`../README.md`): the tiles are built once and never
//! change; the clock's text and the cursor's offset follow the frame signal.

use std::cell::RefCell;

use perf_data::*;
use zgui::{
    elements::{self as e, Box_, Column, Element},
    prelude::*,
    view::AnyView,
};

use crate::run_frames;

pub(crate) const WALL_FILL_CLASSES: [&str; 8] =
    ["wf0", "wf1", "wf2", "wf3", "wf4", "wf5", "wf6", "wf7"];
const WALL_DOT_CLASSES: [&str; 8] = ["wd0", "wd1", "wd2", "wd3", "wd4", "wd5", "wd6", "wd7"];

pub(crate) fn screen() -> AnyView {
    let tier = wall_tier(perf_data::launch().tier);
    let (width, height) = DESKTOP_WINDOW;
    let (columns, rows) = wall_grid(tier, width as f32, height as f32 - 56.0 - WALL_CLOCK_HEIGHT);
    let frame = RwSignal::new(0_u32);
    let index = RefCell::new(FrameIndex::new(perf_data::launch().freeze));
    run_frames(move || {
        let (current, frozen) = {
            let mut index = index.borrow_mut();
            index.advance();
            (index.get(), index.frozen())
        };
        if current != frame.get_untracked() {
            frame.set(current);
        }
        !frozen
    });
    let tiles = tiles(columns, rows, tier);
    let cursor = e::r#box()
        .class("cursor")
        .style_property("transform", move || {
            let tile = wall_cursor(frame.get(), columns * rows);
            Some(format!(
                "translate({}px, {}px)",
                WALL_GAP + (tile % columns) as f32 * (tier.tile_width + WALL_GAP),
                WALL_GAP + (tile / columns) as f32 * (tier.tile_height + WALL_GAP),
            ))
        });
    AnyView::new(
        page("Still wall", frame).child(e::r#box().class("board").child(tiles).child(cursor)),
    )
}

/// The page of a wall screen: the top bar titled `title` and the clock line
/// that follows `frame`, to which the caller adds the body.
pub(crate) fn page(title: &'static str, frame: RwSignal<u32>) -> Element<Column> {
    e::column()
        .class("page")
        .child(
            e::column()
                .class("top")
                .child(e::text().class("top-title").child(title)),
        )
        .child(
            e::column().class("clock").child(
                e::text()
                    .class("clock-text")
                    .child(move || wall_clock(frame.get())),
            ),
        )
}

/// The tiles of a wall `columns` by `rows`, one line of tiles to a row.
pub(crate) fn tiles(columns: usize, rows: usize, tier: WallTier) -> Element<Column> {
    e::column().class("tiles").children((0..rows).map(|line| {
        AnyView::new(e::row().class("line").children(
            (0..columns).map(move |column| AnyView::new(tile(line * columns + column, tier))),
        ))
    }))
}

/// One tile on its own fill.
pub(crate) fn tile(index: usize, tier: WallTier) -> Element<Box_> {
    tile_content(
        e::r#box().class(WALL_FILL_CLASSES[index % PALETTE_RGB.len()]),
        index,
        tier,
    )
}

/// The parts of tile `index` in `base`: its label over a dot and its value,
/// positioned and colored by the wall's style sheet.
pub(crate) fn tile_content(base: Element<Box_>, index: usize, _tier: WallTier) -> Element<Box_> {
    let dot_class = WALL_DOT_CLASSES[(index / PALETTE_RGB.len()) % CHIP_BACKGROUND_RGB.len()];
    base.class("tile")
        .child(e::text().class("tile-label").child(wall_label(index)))
        .child(e::r#box().class("tile-dot").class(dot_class))
        .child(e::text().class("tile-value").child(wall_value(index)))
}
