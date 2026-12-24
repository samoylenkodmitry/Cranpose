//! Repeated flings of a lazy grid, a staggered grid and a pager. `Flings.kt`
//! draws the same screens in Jetpack Compose; the benchmark's README
//! describes them.

use std::rc::Rc;

use cranpose::{LazyItems, prelude::*};
use cranpose_ui::{
    GridCells, HorizontalPager, LazyVerticalGrid, LazyVerticalGridSpec, LazyVerticalStaggeredGrid,
    LazyVerticalStaggeredGridSpec, PagerSpec, rememberLazyGridState,
    rememberLazyStaggeredGridState, rememberPagerState,
};

use super::{clamped_text_options, text_style};
use crate::data::{self, CHIP_BACKGROUND, PALETTE, Post};

/// The posts repeat, so no fling reaches the end inside a measurement window.
const ITEMS: usize = 1_000_000;
const SPACING: f32 = 8.0;
/// Seconds between the starts of two flings, and between two turned pages.
const PERIOD: f32 = 1.0;
/// How fast a fling loses its speed: the share left after this many seconds
/// is 1/e, as on an iPhone.
const DECAY: f32 = 0.325;
/// The height of a cell's picture, in dp, and the steps of a staggered one.
const PICTURE: f32 = 64.0;
const PICTURE_STEP: f32 = 24.0;

/// What flings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlingKind {
    Grid,
    Staggered,
    Pager,
}

impl FlingKind {
    pub fn from_name(name: &str) -> Self {
        match name {
            "staggered" => Self::Staggered,
            "pager" => Self::Pager,
            _ => Self::Grid,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FlingLoad {
    pub kind: FlingKind,
    /// The speed at which each fling starts, in dp a second.
    pub speed: f32,
    /// Cells side by side.
    pub columns: usize,
    /// Lines of cells on a page of the pager.
    pub rows: usize,
}

type Posts = Rc<[Rc<Post>]>;

#[composable]
pub fn FlingsScreen(load: FlingLoad) {
    let posts: Posts = remember(|| data::posts().into_iter().map(Rc::new).collect::<Posts>())
        .with(|posts| posts.clone());
    match load.kind {
        FlingKind::Grid => GridFlings(posts, load),
        FlingKind::Staggered => StaggeredFlings(posts, load),
        FlingKind::Pager => PagerFlings(posts, load),
    }
}

/// How far flings that start each `PERIOD` have gone `time` seconds after the
/// first one, in dp.
fn flung(speed: f32, time: f32) -> f32 {
    let reach = |seconds: f32| speed * DECAY * (1.0 - (-seconds / DECAY).exp());
    let whole = (time / PERIOD).floor();
    whole * reach(PERIOD) + reach(time - whole * PERIOD)
}

/// Moves a list by the flings, frame by frame.
#[composable]
fn Flings(speed: f32, list: LazyListState) {
    LaunchedEffect(speed.to_bits(), async move |scope| {
        let clock = scope.runtime().frame_clock();
        let start = clock.next_frame().await;
        let mut gone = 0.0;
        loop {
            let now = clock.next_frame().await;
            let reached = flung(speed, now.saturating_sub(start) as f32 / 1e9);
            list.dispatch_scroll_delta(gone - reached);
            gone = reached;
        }
    });
}

#[composable]
fn GridFlings(posts: Posts, load: FlingLoad) {
    let state = rememberLazyGridState();
    Flings(load.speed, state.lazy_list_state());
    LazyVerticalGrid(
        Modifier::empty().fill_max_width().weight(1.0),
        state,
        LazyVerticalGridSpec::new(GridCells::Fixed(load.columns))
            .spacing(SPACING)
            .content_padding(PaddingValues::all(SPACING)),
        move |scope| {
            let posts = posts.clone();
            scope.items(
                LazyItems::new(ITEMS)
                    .key(|index| index as u64)
                    .content_type(|_| 0),
                move |index| Cell(posts[index % posts.len()].clone(), PICTURE),
            );
        },
    );
}

#[composable]
fn StaggeredFlings(posts: Posts, load: FlingLoad) {
    let state = rememberLazyStaggeredGridState();
    Flings(load.speed, state.lazy_list_state());
    LazyVerticalStaggeredGrid(
        Modifier::empty().fill_max_width().weight(1.0),
        state,
        LazyVerticalStaggeredGridSpec::new(GridCells::Fixed(load.columns))
            .spacing(SPACING)
            .content_padding(PaddingValues::all(SPACING)),
        move |scope| {
            let posts = posts.clone();
            scope.items(
                LazyItems::new(ITEMS)
                    .key(|index| index as u64)
                    .content_type(|_| 0),
                move |index| {
                    let steps = (index * 3 % 5) as f32;
                    Cell(
                        posts[index % posts.len()].clone(),
                        PICTURE + steps * PICTURE_STEP,
                    );
                },
            );
        },
    );
}

#[composable]
fn PagerFlings(posts: Posts, load: FlingLoad) {
    let state = rememberPagerState(0);
    LaunchedEffect((), async move |scope| {
        let clock = scope.runtime().frame_clock();
        let start = clock.next_frame().await;
        let mut page = 0;
        loop {
            let now = clock.next_frame().await;
            let due = (now.saturating_sub(start) as f32 / 1e9 / PERIOD) as usize;
            if due > page {
                page = due;
                state.animate_scroll_to_page(page);
            }
        }
    });
    HorizontalPager(
        Modifier::empty().fill_max_width().weight(1.0),
        state,
        PagerSpec {
            beyond_viewport_page_count: 0,
            ..PagerSpec::default()
        },
        ITEMS,
        move |page| Page(posts.clone(), page, load),
    );
}

#[composable]
fn Page(posts: Posts, page: usize, load: FlingLoad) {
    Column(
        Modifier::empty().fill_max_size().padding(SPACING),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::spaced_by(SPACING)),
        move || {
            for row in 0..load.rows {
                let posts = posts.clone();
                Row(
                    Modifier::empty().fill_max_width(),
                    RowSpec::new().horizontal_arrangement(LinearArrangement::spaced_by(SPACING)),
                    move || {
                        for column in 0..load.columns {
                            let cell = (page * load.rows + row) * load.columns + column;
                            let post = posts[cell % posts.len()].clone();
                            Box(
                                Modifier::empty().weight(1.0),
                                BoxSpec::default(),
                                move || Cell(post.clone(), PICTURE),
                            );
                        }
                    },
                );
            }
        },
    );
}

/// A card: a picture `picture` dp high with a badge, a title and a name.
#[composable]
fn Cell(post: Rc<Post>, picture: f32) {
    Column(
        Modifier::empty()
            .fill_max_width()
            .background(Color::WHITE)
            .rounded_corners(8.0)
            .padding(6.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::spaced_by(4.0)),
        move || {
            Box(
                Modifier::empty()
                    .fill_max_width()
                    .height(picture)
                    .background(CHIP_BACKGROUND[post.color])
                    .rounded_corners(6.0)
                    .padding(6.0),
                BoxSpec::default(),
                {
                    let color = PALETTE[post.color];
                    move || {
                        Box(
                            Modifier::empty()
                                .size_points(20.0, 20.0)
                                .background(color)
                                .rounded_corners(10.0),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                },
            );
            TextWithOptions(
                post.title.clone(),
                Modifier::empty(),
                text_style(12.0, Color::from_rgb_u8(0x11, 0x18, 0x27), true),
                clamped_text_options(2),
            );
            TextWithOptions(
                post.author.clone(),
                Modifier::empty(),
                text_style(10.0, Color::from_rgb_u8(0x4B, 0x55, 0x63), false),
                clamped_text_options(1),
            );
        },
    );
}
