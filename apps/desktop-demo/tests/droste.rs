// The Droste tab through the shell's own input: every copy of the wall is the
// one wall, so what a press or a key does to one copy shows in all of them.

use std::time::Duration;

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::{RenderStatsSnapshot, WgpuRenderer};
use cranpose_services::{AccessibilityOptions, ProvideAccessibilityOptions};
use cranpose_ui::{Key, KeyEvent, SemanticsNode, SemanticsRole};
use desktop_app::app::{self, DemoTab, TEST_ACTIVE_TAB_STATE};

use crate::liquid_page_support::headless_renderer;

const WINDOW: (u32, u32) = (1200, 800);
const FRAME_STEP: Duration = Duration::from_millis(16);
// The point the copies wind around, in window pixels.
const CENTRE: (f32, f32) = (601.0, 446.0);
// How many times smaller each copy is than the one around it.
const STEP: f32 = 2.2;
// The distance from the centre that lies inside the window on every side.
const REACH: f32 = 350.0;
// Parts of the second copy, in window pixels.
const INNER_TILE: (f32, f32) = (733.0, 329.0);
const INNER_LEGEND: (f32, f32) = (553.0, 314.0);
const INNER_KNOB: ((f32, f32), (f32, f32)) = ((730.0, 618.0), (665.0, 610.0));
// The images the wall shows before its paintings come in, all at once.
const GLAZES: u32 = 5;
// The copies whose changes are large enough to count.
const COUNTED: usize = 4;

// How much motion the person who opens the demo asked for.
#[derive(Clone, Copy, PartialEq)]
enum Motion {
    Full,
    Reduced,
}

struct Droste {
    shell: AppShell<WgpuRenderer>,
}

impl Droste {
    // The tab at rest, with every painting on the wall.
    fn open() -> Option<Self> {
        Some(Self::open_on(DemoTab::Droste, Motion::Reduced)?.at_rest())
    }

    fn at_rest(mut self) -> Self {
        for _ in 0..3000 {
            self.step();
            if self.picture().1.image_cache_size > GLAZES {
                self.settle();
                return self;
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "the wall's paintings fire on worker threads, which take real time"
            )]
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the paintings never came in");
    }

    fn open_on(first: DemoTab, motion: Motion) -> Option<Self> {
        let renderer = headless_renderer("Droste Test Device")?;
        let root_key = cranpose_core::location_key(file!(), line!(), column!());
        let shell = AppShell::new_with_size_and_density(
            renderer,
            root_key,
            move || {
                ProvideAccessibilityOptions(
                    AccessibilityOptions {
                        reduce_motion: motion == Motion::Reduced,
                        ..Default::default()
                    },
                    move || app::combined_app_with_initial_tab(Some(first)),
                );
            },
            WINDOW,
            (WINDOW.0 as f32, WINDOW.1 as f32),
            1.0,
        );
        Some(Self { shell })
    }

    fn show(&mut self, page: DemoTab) {
        TEST_ACTIVE_TAB_STATE.with(|state| {
            state.borrow().expect("the demo keeps its tab").set(page);
        });
        self.step();
    }

    fn step(&mut self) {
        self.shell.update_after_exact_interval(FRAME_STEP);
    }

    fn picture(&mut self) -> (Vec<u8>, RenderStatsSnapshot) {
        let renderer = self.shell.renderer();
        let pixels = renderer
            .capture_frame_with_scale(WINDOW.0, WINDOW.1, 1.0)
            .expect("the wall draws a frame")
            .pixels;
        let stats = renderer
            .last_frame_stats()
            .expect("the renderer publishes frame statistics");
        (pixels, stats)
    }

    // Runs frames until nothing asks for one.
    fn settle(&mut self) -> Vec<u8> {
        let mut last = Vec::new();
        for _ in 0..200 {
            for _ in 0..12 {
                self.step();
            }
            let (picture, _) = self.picture();
            if picture == last && !self.shell.needs_update() {
                return picture;
            }
            last = picture;
        }
        panic!("the wall never came to rest");
    }

    fn press(&mut self, (x, y): (f32, f32)) {
        self.shell.set_cursor(x, y);
        self.shell.pointer_pressed();
        self.step();
    }

    fn release(&mut self) {
        self.shell.pointer_released();
        self.step();
    }

    fn move_to(&mut self, from: (f32, f32), to: (f32, f32)) {
        for step in 1..=10 {
            let part = step as f32 / 10.0;
            self.shell.set_cursor(
                from.0 + (to.0 - from.0) * part,
                from.1 + (to.1 - from.1) * part,
            );
            self.step();
        }
    }

    fn tap(&mut self, at: (f32, f32)) {
        self.press(at);
        self.release();
    }

    fn key(&mut self, key: Key, text: &str) {
        self.shell.on_key_event(&KeyEvent::key_down(key, text));
        self.shell.on_key_event(&KeyEvent::key_up(key));
        self.step();
    }

    // Pushes the wall by a page. No frame of its fall may draw a part of it.
    fn fall(&mut self, page: Key) {
        self.key(page, "");
        for _ in 0..60 {
            let (_, stats) = self.picture();
            assert_eq!(
                (stats.isolated_layer_renders, stats.effect_applies),
                (0, 0),
                "a frame of the fall drew the wall again"
            );
            self.step();
        }
    }

    fn assert_one_slab_drawn(&mut self, what: &str) {
        let (_, stats) = self.picture();
        assert_eq!(
            (stats.isolated_layer_renders, stats.effect_applies),
            (1, 0),
            "{what} draws one slab: {:?}",
            stats.top_isolated_layers
        );
        let window = u64::from(WINDOW.0) * u64::from(WINDOW.1);
        assert!(
            stats.isolated_layer_pixels < window / 2,
            "{what} draws {} pixels",
            stats.isolated_layer_pixels
        );
    }

    // How far the knob winds the wall, as a screen reader hears it.
    fn wind(&mut self) -> f32 {
        fn find(node: &SemanticsNode) -> Option<f32> {
            node.details
                .as_ref()
                .and_then(|details| Some(details.progress.as_ref()?.current))
                .or_else(|| node.children.iter().find_map(find))
        }
        self.shell.set_semantics_enabled(true);
        self.step();
        let tree = self
            .shell
            .semantics_tree()
            .expect("the wall tells its parts");
        find(tree.root()).expect("the wall has a knob")
    }

    // The words on the legend, as a screen reader hears them.
    fn words(&mut self) -> String {
        fn find(node: &SemanticsNode) -> Option<String> {
            match &node.role {
                SemanticsRole::Text { value }
                    if node
                        .details
                        .as_ref()
                        .is_some_and(|details| details.editable_text) =>
                {
                    Some(value.as_str().to_owned())
                }
                _ => node.children.iter().find_map(find),
            }
        }
        self.shell.set_semantics_enabled(true);
        self.step();
        let tree = self
            .shell
            .semantics_tree()
            .expect("the wall tells its parts");
        find(tree.root()).expect("the wall has a legend")
    }

    // What the wall's parts tell a screen reader, in their order.
    fn told(&mut self) -> Vec<String> {
        fn collect(node: &SemanticsNode, told: &mut Vec<String>) {
            told.extend(node.description.clone());
            for child in &node.children {
                collect(child, told);
            }
        }
        self.shell.set_semantics_enabled(true);
        self.step();
        let mut told = Vec::new();
        if let Some(tree) = self.shell.semantics_tree() {
            collect(tree.root(), &mut told);
        }
        told
    }
}

// How many pixels changed in each ring around the centre, from the outer one
// in. A ring is as wide as the step from one copy to the next, so each holds
// every part of the wall once.
fn changed_by_ring(before: &[u8], after: &[u8]) -> [usize; COUNTED] {
    let mut changed = [0; COUNTED];
    let pixels = before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0);
    let places = (0..WINDOW.1).flat_map(|y| (0..WINDOW.0).map(move |x| (x as f32, y as f32)));
    for ((x, y), (old, new)) in places.zip(pixels) {
        if !old.iter().zip(new).any(|(a, b)| a.abs_diff(*b) > 2) {
            continue;
        }
        let distance = (x - CENTRE.0).hypot(y - CENTRE.1);
        let mut outer = REACH;
        for count in &mut changed {
            let inner = outer / STEP;
            if distance > inner && distance <= outer {
                *count += 1;
            }
            outer = inner;
        }
    }
    changed
}

fn assert_in_every_copy(before: &[u8], after: &[u8], what: &str) {
    let changed = changed_by_ring(before, after);
    eprintln!("[droste] {what} changed {changed:?} pixels, from the outer copy in");
    assert!(
        changed.iter().all(|count| *count > 0),
        "{what} left a copy as it was: {changed:?}"
    );
}

#[test]
fn a_tap_on_a_tile_of_an_inner_copy_paints_it_anew_in_every_copy() {
    let Some(mut tab) = Droste::open() else {
        eprintln!("skipping the Droste tap test: no headless GPU");
        return;
    };
    let before = tab.settle();
    let told = tab.told();
    tab.tap(INNER_TILE);
    let after = tab.settle();
    let tiles = tab.told();
    let anew: Vec<_> = told.iter().zip(&tiles).filter(|(a, b)| a != b).collect();
    assert_eq!(anew.len(), 1, "a tap paints one tile anew: {anew:?}");
    assert_in_every_copy(&before, &after, "the tap");
}

#[test]
fn typing_on_the_legend_of_an_inner_copy_changes_the_words_in_every_copy() {
    let Some(mut tab) = Droste::open() else {
        eprintln!("skipping the Droste typing test: no headless GPU");
        return;
    };
    tab.tap(INNER_LEGEND);
    let before = tab.settle();
    for (key, text) in [
        (Key::D, "d"),
        (Key::E, "e"),
        (Key::L, "l"),
        (Key::F, "f"),
        (Key::T, "t"),
    ] {
        tab.key(key, text);
    }
    let after = tab.settle();
    assert_in_every_copy(&before, &after, "the typing");
}

#[test]
fn a_drag_of_the_knob_in_an_inner_copy_winds_the_wall() {
    let Some(mut tab) = Droste::open() else {
        eprintln!("skipping the Droste wind test: no headless GPU");
        return;
    };
    let wound = tab.settle();
    let told = tab.wind();
    let (from, to) = INNER_KNOB;
    tab.press(from);
    tab.move_to(from, to);
    let unwound = tab.settle();
    assert_in_every_copy(&wound, &unwound, "the wind");
    assert!(tab.wind() < told, "the reader still hears a wind of {told}");
    // The knob turned away under the pointer, which still holds it.
    tab.shell.set_cursor(from.0, from.1);
    let back = tab.settle();
    tab.release();
    let left = different(&wound, &back);
    assert!(left < 100, "the way back left {left} pixels different");
    tab.tap((from.0 - 30.0, from.1));
    assert!(tab.wind() < told, "a tap on the rail left the knob alone");
}

// The rail takes a tap and a drag along it. A finger that goes across it, as
// one that swipes over the wall does, falls into the wall.
#[test]
fn a_drag_across_the_rail_falls_and_leaves_the_wind() {
    let Some(mut tab) = Droste::open() else {
        eprintln!("skipping the Droste rail test: no headless GPU");
        return;
    };
    let ((x, y), _) = INNER_KNOB;
    let on_the_rail = (x - 30.0, y);
    let wind = tab.wind();
    let wound = tab.settle();
    tab.press(on_the_rail);
    tab.move_to(on_the_rail, (on_the_rail.0, y - 150.0));
    tab.release();
    let fallen = tab.settle();
    assert_eq!(tab.wind(), wind, "a drag across the rail moved the knob");
    assert_in_every_copy(&wound, &fallen, "the fall");
}

// The words and the knob change with every key and every step of a drag, and
// a tapped tile comes with a ripple, so each draws the part it lies on and
// leaves the wall as it is.
#[test]
fn a_moved_knob_a_tapped_tile_and_a_typed_letter_draw_only_their_part() {
    let Some(mut tab) = Droste::open() else {
        eprintln!("skipping the Droste redraw test: no headless GPU");
        return;
    };
    let ((x, y), _) = INNER_KNOB;
    tab.press((x, y));
    tab.settle();
    tab.shell.set_cursor(x - 10.0, y);
    tab.step();
    tab.assert_one_slab_drawn("a moved knob");
    // Back, so the wall's parts lie where they lay.
    tab.shell.set_cursor(x, y);
    tab.step();
    tab.release();
    tab.settle();
    tab.tap(INNER_TILE);
    tab.assert_one_slab_drawn("a tapped tile");
    tab.settle();
    // Last, because the legend's cursor blinks from here on.
    tab.tap(INNER_LEGEND);
    tab.settle();
    tab.key(Key::Backspace, "");
    tab.assert_one_slab_drawn("a typed letter");
}

// The pages after it pay nothing for the wall once their first frames gave
// the renderer time to let go of what they do not draw.
#[test]
fn a_closed_wall_leaves_no_texture_behind() {
    let held_after = |window: Option<Droste>| {
        let mut tab = window?;
        tab.show(DemoTab::Counter);
        for _ in 0..200 {
            tab.step();
            tab.picture();
        }
        let (_, stats) = tab.picture();
        Some((stats.retained_texture_bytes, stats.image_cache_size))
    };
    // One window at a time: the tab a test turns is that of the newest one.
    let after_the_wall = held_after(Droste::open());
    let after_another_page = held_after(Droste::open_on(DemoTab::Layout, Motion::Reduced));
    if after_the_wall.is_none() {
        eprintln!("skipping the Droste memory test: no headless GPU");
    }
    assert_eq!(after_the_wall, after_another_page);
}

#[test]
fn each_visit_lays_the_tiles_in_another_order() {
    let Some(mut tab) = Droste::open_on(DemoTab::Droste, Motion::Reduced) else {
        eprintln!("skipping the Droste visit test: no headless GPU");
        return;
    };
    let first = tab.told();
    tab.show(DemoTab::Counter);
    tab.show(DemoTab::Droste);
    let second = tab.told();
    assert_eq!(first.len(), second.len(), "a visit lost a part of the wall");
    assert_ne!(first, second, "two visits showed the same wall");
}

// The opening leaves the first words of the legend selected: a letter takes
// their place without a tap. The arrows still move the wall.
#[test]
fn the_opening_offers_the_first_words_to_a_letter() {
    let Some(tab) = Droste::open_on(DemoTab::Droste, Motion::Full) else {
        eprintln!("skipping the Droste opening test: no headless GPU");
        return;
    };
    let mut tab = tab.at_rest();
    assert_eq!(tab.words(), "Type over me. Every copy changes.");
    let hung = tab.settle();
    assert_eq!(
        tab.shell.next_event_time(),
        None,
        "the selected words hold a timer"
    );
    tab.key(Key::DirectionDown, "");
    let fallen = tab.settle();
    assert!(
        different(&hung, &fallen) > hung.len() / 40,
        "the arrow left the wall where it hung"
    );
    tab.key(Key::H, "H");
    assert_eq!(tab.words(), "H Every copy changes.");
}

// The light comes back after five copies, and only the numbers on the brass
// plates tell how deep the wall fell.
#[test]
fn a_fall_through_five_copies_shows_the_first_picture_under_higher_numbers() {
    let Some(mut tab) = Droste::open() else {
        eprintln!("skipping the Droste fall test: no headless GPU");
        return;
    };
    // The first push takes the words off the wall that tell how to fall in.
    let hinting = tab.settle();
    tab.fall(Key::PageUp);
    tab.fall(Key::PageDown);
    let before = tab.settle();
    assert_in_every_copy(&hinting, &before, "the first push");
    for _ in 0..5 {
        tab.fall(Key::PageDown);
    }
    let after = tab.settle();
    let changed = different(&before, &after);
    eprintln!("[droste] five copies further {changed} pixels differ");
    assert!(changed > 0, "the plates kept their numbers");
    assert!(changed < 1500, "{changed} pixels differ after five copies");
}

#[test]
fn a_wall_at_rest_asks_for_no_frame() {
    let Some(mut tab) = Droste::open() else {
        eprintln!("skipping the Droste rest test: no headless GPU");
        return;
    };
    tab.settle();
    assert!(
        !tab.shell.needs_update(),
        "the wall at rest asks for a frame"
    );
    assert_eq!(
        tab.shell.next_event_time(),
        None,
        "the wall at rest holds a timer"
    );
    tab.tap(INNER_LEGEND);
    tab.settle();
    assert!(
        !tab.shell.needs_update(),
        "the wall asks for a frame while the legend waits for a key"
    );
    assert!(
        tab.shell.next_event_time().is_some(),
        "the tap put no cursor into the legend"
    );
}

fn different(before: &[u8], after: &[u8]) -> usize {
    before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0)
        .filter(|(old, new)| old.iter().zip(*new).any(|(a, b)| a.abs_diff(*b) > 10))
        .count()
}
