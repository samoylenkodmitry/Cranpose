//! A scroll moves the content once it adds up to half a device pixel, as in
//! Compose. The frames before draw the picture that is there, so none of them
//! is drawn, and no part of the scroll is lost.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_foundation::lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState};
use cranpose_testing::robot::TestRenderer;
use cranpose_ui::{
    AnimateScroll, Box, BoxSpec, Column, ColumnSpec, HorizontalPager, LazyColumn, LazyColumnSpec,
    Modifier, PagerSpec, PagerState, ScrollState, SettlePolicy, composable, rememberPagerState,
    round_scaling_list::CentreAnchor,
    widgets::wear::{
        WearScalingLazyColumn, WearScalingLazyColumnSpec, WearScalingListState,
        rememberWearScalingListState,
    },
};

const PAGE: f32 = 960.0;
const PAGES: usize = 20;
const FRAME: u64 = 16_666_667;

#[derive(Clone, Copy, PartialEq)]
enum Scroller {
    List(LazyListState),
    Column(ScrollState),
    Pager(PagerState),
    Wear(WearScalingListState),
}

impl Scroller {
    // How far the content stands past its start.
    fn position(self) -> f32 {
        let of = |list: LazyListState| {
            list.first_visible_item_index() as f32 * PAGE + list.first_visible_item_scroll_offset()
        };
        match self {
            Self::List(list) => of(list),
            Self::Pager(pager) => of(pager.lazy_list_state()),
            Self::Column(scroll) => scroll.value(),
            Self::Wear(list) => list.layout_info().scrolled(),
        }
    }

    fn animate_a_page(self) {
        match self {
            Self::List(list) => list.animate_scroll_to_item(1, 0.0),
            Self::Pager(pager) => pager.animate_scroll_to_page(1),
            Self::Column(scroll) => scroll.animate_scroll_to(PAGE),
            Self::Wear(list) => list.animate_scroll_to_item(1, 0.0),
        }
    }

    // Every release goes to `target`.
    fn settle_at(self, target: f32) {
        let policy = Some(SettlePolicy::new(move |_, _| target));
        match self {
            Self::List(list) => list.set_settle_policy(policy),
            Self::Pager(pager) => pager.lazy_list_state().set_settle_policy(policy),
            Self::Column(scroll) => scroll.set_settle_policy(policy),
            Self::Wear(_) => {}
        }
    }

    fn scroll_by(self, delta: f32) {
        match self {
            Self::List(list) => list.dispatch_scroll_delta(-delta),
            Self::Pager(pager) => pager.lazy_list_state().dispatch_scroll_delta(-delta),
            Self::Column(scroll) => scroll.dispatch_raw_delta(delta),
            Self::Wear(list) => list.dispatch_raw_delta(delta),
        };
    }
}

type Shown = Rc<Cell<Option<Scroller>>>;

#[composable]
fn Page() {
    Box(
        Modifier::empty().size_points(PAGE, PAGE),
        BoxSpec::default(),
        || {},
    );
}

#[composable]
fn List(shown: Shown) {
    let state = rememberLazyListState();
    shown.set(Some(Scroller::List(state)));
    LazyColumn(
        Modifier::empty().fill_max_size(),
        state,
        LazyColumnSpec::default(),
        |scope| scope.items(LazyItems::new(PAGES), |_| Page()),
    );
}

#[composable]
fn ScrollingColumn(shown: Shown) {
    let state = cranpose_ui::rememberScrollState!(0.0);
    shown.set(Some(Scroller::Column(state)));
    Column(
        Modifier::empty()
            .fill_max_size()
            .vertical_scroll(state, false),
        ColumnSpec::default(),
        || {
            for _ in 0..PAGES {
                Page();
            }
        },
    );
}

#[composable]
fn Pager(shown: Shown) {
    let state = rememberPagerState(0);
    shown.set(Some(Scroller::Pager(state)));
    HorizontalPager(
        Modifier::empty().fill_max_size(),
        state,
        PagerSpec::default(),
        PAGES,
        |_| Page(),
    );
}

type Content = (&'static str, fn(Shown));

const CONTENTS: [Content; 3] = [
    ("list", List),
    ("column", ScrollingColumn),
    ("pager", Pager),
];

#[composable]
fn WearList(shown: Shown) {
    let state = rememberWearScalingListState(CentreAnchor::default());
    shown.set(Some(Scroller::Wear(state)));
    WearScalingLazyColumn(
        Modifier::empty().fill_max_size(),
        state,
        WearScalingLazyColumnSpec::default(),
        |scope| scope.items(PAGES, |_| Page()),
    );
}

struct Screen {
    shell: AppShell<TestRenderer>,
    scroller: Scroller,
    time: u64,
}

impl Screen {
    fn new(content: fn(Shown), density: f32) -> Self {
        let shown = Shown::default();
        let composed = Rc::clone(&shown);
        let shell = AppShell::new_with_size_and_density(
            TestRenderer::default(),
            location_key(file!(), line!(), column!()),
            move || content(Rc::clone(&composed)),
            (960, 960),
            (PAGE, PAGE),
            density,
        );
        let scroller = shown.get().expect("composed");
        let mut screen = Self {
            shell,
            scroller,
            time: 0,
        };
        for _ in 0..4 {
            screen.frame();
        }
        screen
    }

    // Runs a frame. Tells whether it draws.
    fn frame(&mut self) -> bool {
        self.time += FRAME;
        self.shell
            .update_at_frame_time_nanos(self.time)
            .visual_changed
    }

    fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        const STEPS: u8 = 10;
        self.shell.set_cursor(from.0, from.1);
        self.shell.pointer_pressed();
        for step in 1..=STEPS {
            let part = f32::from(step) / f32::from(STEPS);
            self.shell.set_cursor(
                from.0 + (to.0 - from.0) * part,
                from.1 + (to.1 - from.1) * part,
            );
            self.frame();
        }
        self.shell.pointer_released();
    }
}

#[test]
fn a_page_turn_draws_the_frames_that_move_it_by_half_a_pixel() {
    // On a TV stick Compose turns a page of 1920 pixels in 17 frames of 60 Hz.
    for (density, frames) in [(1.0, 16), (2.0, 17), (4.0, 18)] {
        for (name, content) in CONTENTS {
            let mut screen = Screen::new(content, density);
            screen.scroller.animate_a_page();
            let mut drawn = 0;
            for frame in 1..60 {
                let from = screen.scroller.position();
                let draws = screen.frame();
                let to = screen.scroller.position();
                drawn += usize::from(draws);
                assert!(
                    !draws || (to - from) * density > 0.5,
                    "{name} at density {density}: frame {frame} draws a move from {from} to {to}"
                );
            }
            assert_eq!(
                (screen.scroller.position(), drawn),
                (PAGE, frames),
                "{name} at density {density}"
            );
        }
    }
}

#[test]
fn short_scrolls_add_up() {
    let density = 2.0;
    let wear: Content = ("wear list", WearList);
    for (name, content) in CONTENTS.into_iter().chain([wear]) {
        let mut screen = Screen::new(content, density);
        let start = screen.scroller.position();
        let (mut sum, mut path, mut drawn) = (0.0, 0.0, 0.0);
        for step in [0.1_f32, 0.07, -0.05].into_iter().cycle().take(300) {
            sum += step;
            path += step.abs();
            screen.scroller.scroll_by(step);
            drawn += f32::from(u8::from(screen.frame()));
            let position = screen.scroller.position() - start;
            assert!(
                (position - sum).abs() * density < 0.501,
                "{name}: the scrolls add up to {sum}, the content stands at {position}"
            );
        }
        assert!(
            sum > 10.0 && drawn <= path * density / 0.5,
            "{name}: {drawn} frames draw a way of {path}"
        );
    }
}

#[test]
fn a_released_scroll_rests_on_its_target() {
    const TARGET: f32 = 100.0;
    for (name, content) in CONTENTS {
        let mut screen = Screen::new(content, 1.0);
        screen.scroller.settle_at(TARGET);
        screen.drag((700.0, 700.0), (550.0, 550.0));
        for _ in 0..90 {
            screen.frame();
        }
        let position = screen.scroller.position();
        assert!(
            (position - TARGET).abs() < 0.001,
            "{name} rests at {position}"
        );
    }
}
