use std::{cell::Cell, rc::Rc, time::Duration};

use cranpose_animation::{Easing, animateFloatAsState, tween};
use cranpose_core::{State, derivedStateOf, remember, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui::{
    DragAfterLongPress, Indication, Modifier, Point, ProgressBarRangeInfo, SemanticsConfiguration,
    SemanticsSetProgress, Size, current_density,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{
    Brush, Color, GraphicsLayer, LayerShape, RenderEffect, RoundedCornerShape,
};
use cranpose_ui_layout::Alignment;

use crate::theme::liquid_colors;

// The iOS 27 page control, measured on the simulator at 3x: dots 23/3 points
// across, 53/3 points apart center to center, with the touch area 28 points
// tall. The current dot is white and the others white at 45%, made for the
// photos and dark screens a pager usually shows.
const DOT: f32 = 23.0 / 3.0;
const PITCH: f32 = 53.0 / 3.0;
const HEIGHT: f32 = 28.0;
const OTHER_ALPHA: f32 = 0.45;

// A finger that rests for 180 ms lays a capsule of blurred background under the
// dots, 15 points past them on either side and 77/3 points tall. It comes and
// goes in 120 ms. The other dots are a quarter of black on it in a light theme
// and a quarter of white in a dark one. The finger then turns a page for each
// 53/3 points of its way.
const HOLD: Duration = Duration::from_millis(180);
const CAPSULE_MS: u64 = 120;
const CAPSULE_EASING: Easing = Easing::CubicBezier(0.215, 0.61, 0.355, 1.0);
const CAPSULE_PADDING: f32 = 15.0;
const CAPSULE_HEIGHT: f32 = 77.0 / 3.0;
const CAPSULE_BLUR: f32 = 60.0;
const CAPSULE_LIGHT: Color = Color::from_rgba_u8(240, 240, 240, 158);
const CAPSULE_DARK: Color = Color::from_rgba_u8(46, 46, 46, 166);
const HELD_OTHER_ALPHA: f32 = 0.25;

/// A row of dots that shows which of `page_count` pages is `current_page`.
/// A tap on the left of the current dot turns back a page and on its right
/// turns forward one; `on_page_change` receives the requested page. A finger
/// that rests on the dots and then slides turns the pages one by one. Readers
/// hear "page N of M" and can step it like a slider.
///
/// UIKit's `UIPageControl`, the indicator of SwiftUI's `TabView(.page)`.
#[composable]
pub fn LiquidPageControl(
    modifier: Modifier,
    page_count: usize,
    current_page: usize,
    on_page_change: impl Fn(usize) + 'static,
) {
    let pages = Pages {
        count: page_count,
        current: current_page.min(page_count.saturating_sub(1)),
        turn: Rc::new(on_page_change),
    };
    let width = PITCH * pages.last() as f32 + DOT;
    let dark = liquid_colors().is_dark;
    let held = rememberMutableStateOf(|| false);
    let held_from = remember(|| Rc::new(Cell::new((0.0, 0)))).with(Rc::clone);
    let shown = animateFloatAsState(
        f32::from(held.get()),
        tween(CAPSULE_MS, CAPSULE_EASING),
        "liquid-page-capsule",
    );
    let has_capsule = derivedStateOf(move || shown.get() > 0.0).get();
    let (tapped, dragged, read) = (pages.clone(), pages.clone(), pages.clone());
    Box(
        modifier
            .size(Size::new(width, HEIGHT))
            .clickable_with_indication(Indication::NONE, move |at: Point| tapped.tap(at.x))
            .drag_after_long_press(HOLD, move |step| match step {
                DragAfterLongPress::Start(at) => {
                    held_from.set((at.x, dragged.current));
                    held.set(true);
                }
                DragAfterLongPress::Drag(at) => {
                    let (from, page) = held_from.get();
                    dragged.turn_to(page as f32 + ((at.x - from) / PITCH).trunc());
                }
                DragAfterLongPress::End(_) | DragAfterLongPress::Cancel => held.set(false),
            })
            .semantics(move |config: &mut SemanticsConfiguration| read.describe(config))
            .draw_with_content(move |scope| {
                scope.draw_content();
                let other = match (held.get(), dark) {
                    (false, _) => Color::WHITE.with_alpha(OTHER_ALPHA),
                    (true, false) => Color::BLACK.with_alpha(HELD_OTHER_ALPHA),
                    (true, true) => Color::WHITE.with_alpha(HELD_OTHER_ALPHA),
                };
                for page in 0..pages.count {
                    let here = page == pages.current;
                    scope.draw_circle(
                        Brush::solid(if here { Color::WHITE } else { other }),
                        Point::new(DOT * 0.5 + PITCH * page as f32, HEIGHT * 0.5),
                        DOT * 0.5,
                    );
                }
            }),
        BoxSpec::default().content_alignment(Alignment::CENTER),
        move || {
            if has_capsule {
                Capsule(width, shown);
            }
        },
    );
}

// The pages behind the dots.
#[derive(Clone)]
struct Pages {
    count: usize,
    current: usize,
    turn: Rc<dyn Fn(usize)>,
}

impl Pages {
    fn last(&self) -> usize {
        self.count.saturating_sub(1)
    }

    // Turns to the page nearest to `page`.
    fn turn_to(&self, page: f32) {
        let next = (1..=self.last())
            .take_while(|&next| next as f32 - 0.5 <= page)
            .count();
        if next != self.current {
            (self.turn)(next);
        }
    }

    // A tap beside the current dot turns a page that way.
    fn tap(&self, x: f32) {
        let current = self.current as f32;
        let forward = x >= DOT * 0.5 + PITCH * current;
        self.turn_to(if forward {
            current + 1.0
        } else {
            current - 1.0
        });
    }

    fn describe(&self, config: &mut SemanticsConfiguration) {
        config.state_description = Some(format!("{} / {}", self.current + 1, self.count));
        config.progress = Some(ProgressBarRangeInfo::new(
            self.current as f32,
            0.0,
            self.last() as f32,
            u32::try_from(self.last().saturating_sub(1)).unwrap_or(u32::MAX),
        ));
        let pages = self.clone();
        config.set_progress = Some(SemanticsSetProgress::new(move |page: f32| {
            pages.turn_to(page);
            true
        }));
    }
}

// The blurred background under the dots of a held page control. The dots are
// `width` wide.
#[composable]
fn Capsule(width: f32, shown: State<f32>) {
    let fill = if liquid_colors().is_dark {
        CAPSULE_DARK
    } else {
        CAPSULE_LIGHT
    };
    let shape = LayerShape::Rounded(RoundedCornerShape::uniform(CAPSULE_HEIGHT * 0.5));
    Box(
        Modifier::empty()
            .required_size(Size::new(width + 2.0 * CAPSULE_PADDING, CAPSULE_HEIGHT))
            .graphics_layer(move || GraphicsLayer {
                alpha: shown.get(),
                backdrop_effect: Some(RenderEffect::blur(CAPSULE_BLUR * current_density())),
                shape,
                clip: true,
                ..Default::default()
            })
            .draw_behind(move |scope| scope.draw_rect(Brush::solid(fill))),
        BoxSpec::default(),
        || {},
    );
}
