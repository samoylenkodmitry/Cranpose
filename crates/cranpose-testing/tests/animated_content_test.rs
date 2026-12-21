//! `AnimatedContent` frame by frame: the content that comes and the content
//! that goes slide by their own widths, nothing recomposes while they move,
//! the content that went leaves the composition, a change back brings it
//! back from where it was, and the container is as large as the largest
//! content or follows a `SizeTransform`.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, remember, rememberMutableStateOf};
use cranpose_testing::{ComposeTestRule, create_headless_robot_test};
use cranpose_ui::{
    AnimatedContent, Box, BoxSpec, ContentTransform, LayoutBox, LayoutDirection, LayoutEngine,
    Modifier, ProvideLayoutDirection, Size, SizeTransform, SlideDirection, slide_in_horizontally,
    slide_into_container, slide_out_horizontally, slide_out_of_container,
};

const FRAME: u64 = 16_666_667;

/// Content `A` is 10 by 10 and `B` 30 by 20, so a test tells them apart by
/// width.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    A,
    B,
}

impl Page {
    fn size(self) -> Size {
        match self {
            Self::A => Size::new(10.0, 10.0),
            Self::B => Size::new(30.0, 20.0),
        }
    }
}

struct Screen {
    rule: ComposeTestRule,
    target: MutableState<Page>,
    /// Times the content closure ran, and times `A` was created afresh.
    runs: Rc<Cell<usize>>,
    a_created: Rc<Cell<usize>>,
    now: u64,
}

/// B comes in from the right and A leaves to the left, by their widths.
fn slide(sized: bool) -> ContentTransform {
    let transform = slide_in_horizontally(1.0).together_with(slide_out_horizontally(-1.0));
    if sized {
        transform.using(SizeTransform::default())
    } else {
        transform
    }
}

impl Screen {
    fn new(sized: bool) -> Self {
        Self::with(move || slide(sized), LayoutDirection::Ltr)
    }

    fn with(
        transform: impl Fn() -> ContentTransform + 'static,
        direction: LayoutDirection,
    ) -> Self {
        let transform = Rc::new(transform);
        let mut rule = ComposeTestRule::new();
        let target = MutableState::with_runtime(Page::A, rule.runtime_handle());
        let runs = Rc::new(Cell::new(0));
        let a_created = Rc::new(Cell::new(0));
        let (ran, created) = (Rc::clone(&runs), Rc::clone(&a_created));
        rule.set_content(move || {
            let ran = Rc::clone(&ran);
            let created = Rc::clone(&created);
            let transform = Rc::clone(&transform);
            ProvideLayoutDirection(direction, move || {
                AnimatedContent(
                    target.get(),
                    move |_, _| transform(),
                    move |page: Page| {
                        ran.set(ran.get() + 1);
                        if page == Page::A {
                            let created = Rc::clone(&created);
                            remember(move || created.set(created.get() + 1));
                        }
                        Box(
                            Modifier::empty().size(page.size()),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            });
        })
        .expect("compose");
        Self {
            rule,
            target,
            runs,
            a_created,
            now: 0,
        }
    }

    /// Runs frames with a layout after each, as an app does.
    fn frames(&mut self, count: u64) {
        for _ in 0..count {
            self.now += FRAME;
            self.rule.advance_frame(self.now).expect("frame");
            self.layout();
        }
    }

    fn layout(&mut self) -> LayoutBox {
        let root = self.rule.root_id().expect("root");
        self.rule
            .applier_handle()
            .compute_layout(root, Size::new(200.0, 200.0))
            .expect("layout")
            .root()
            .clone()
    }

    /// The horizontal translation of the layer around `page`, or `None`
    /// when that content is not composed.
    fn shift(&mut self, page: Page) -> Option<f32> {
        layer_shift(&self.layout(), page.size().width)
    }

    fn container(&mut self) -> Size {
        let root = self.layout();
        Size::new(root.rect.width, root.rect.height)
    }
}

fn layer_shift(node: &LayoutBox, width: f32) -> Option<f32> {
    if let Some(layer) = node.node_data.modifier_slices().graphics_layer()
        && node
            .children
            .first()
            .is_some_and(|child| child.rect.width == width)
    {
        return Some(layer.translation_x);
    }
    node.children
        .iter()
        .find_map(|child| layer_shift(child, width))
}

#[test]
fn both_contents_slide_by_their_widths_and_nothing_recomposes_on_the_way() {
    let mut screen = Screen::new(false);
    assert_eq!(screen.shift(Page::A), Some(0.0), "the first content rests");
    screen.target.set(Page::B);
    screen.frames(1);
    let runs = screen.runs.get();
    screen.frames(6);
    let b = screen.shift(Page::B).expect("B comes in");
    let a = screen.shift(Page::A).expect("A goes out");
    assert!(
        b > 0.0 && b < 30.0,
        "B is part of its width to the right: {b}"
    );
    assert!(
        a < 0.0 && a > -10.0,
        "A is part of its width to the left: {a}"
    );
    assert_eq!(screen.runs.get(), runs, "the frames moved layers only");
    screen.frames(30);
    assert_eq!(screen.shift(Page::A), None, "A left after its exit");
    assert_eq!(screen.shift(Page::B), Some(0.0));
}

#[test]
fn a_change_back_brings_the_leaving_content_back_from_where_it_was() {
    let mut screen = Screen::new(false);
    screen.target.set(Page::B);
    screen.frames(6);
    let leaving = screen.shift(Page::A).expect("A goes out");
    screen.target.set(Page::A);
    screen.frames(2);
    let back = screen.shift(Page::A).expect("A comes back");
    // The spring keeps A's momentum for a moment; A stays on the side it
    // left by and does not jump to the side B came from.
    assert!(
        back < 0.0,
        "A turns back the way it went: {back} from {leaving}"
    );
    screen.frames(30);
    assert_eq!(screen.shift(Page::A), Some(0.0));
    assert_eq!(screen.shift(Page::B), None);
    assert_eq!(screen.a_created.get(), 1, "A kept its composition");
}

#[test]
fn the_container_holds_the_largest_content_during_a_change() {
    let mut screen = Screen::new(false);
    assert_eq!(screen.container(), Page::A.size());
    screen.target.set(Page::B);
    screen.frames(2);
    assert_eq!(screen.container(), Page::B.size());
    screen.target.set(Page::A);
    screen.frames(2);
    assert_eq!(screen.container(), Page::B.size(), "B is still leaving");
    screen.frames(30);
    assert_eq!(screen.container(), Page::A.size());
}

#[test]
fn a_size_transform_animates_the_container_to_the_new_content() {
    let mut screen = Screen::new(true);
    assert_eq!(screen.container(), Page::A.size());
    screen.target.set(Page::B);
    screen.frames(6);
    let size = screen.container();
    assert!(
        size.width > 10.0 && size.width < 30.0 && size.height > 10.0 && size.height < 20.0,
        "the size is on its way: {size:?}"
    );
    screen.frames(40);
    assert_eq!(screen.container(), Page::B.size());
}

#[derive(Clone, PartialEq, Debug)]
struct Item {
    id: u32,
    text: &'static str,
}

#[test]
fn a_target_with_the_shown_key_changes_the_content_in_place() {
    use std::cell::RefCell;

    use cranpose_ui::{AnimatedContentWithKey, fade_in, fade_out};

    let mut rule = ComposeTestRule::new();
    let target = MutableState::with_runtime(Item { id: 1, text: "a" }, rule.runtime_handle());
    let composed: Rc<RefCell<Vec<Item>>> = Rc::default();
    let log = Rc::clone(&composed);
    rule.set_content(move || {
        let log = Rc::clone(&log);
        AnimatedContentWithKey(
            target.get(),
            |item: &Item| item.id,
            |_, _| fade_in().together_with(fade_out()),
            move |item: Item| log.borrow_mut().push(item),
        );
    })
    .expect("compose");
    let mut now = 0;
    let mut frame = |rule: &mut ComposeTestRule| {
        now += FRAME;
        rule.advance_frame(now).expect("frame");
    };
    composed.borrow_mut().clear();

    target.set(Item { id: 1, text: "b" });
    frame(&mut rule);
    assert_eq!(
        *composed.borrow(),
        [Item { id: 1, text: "b" }],
        "the same key: the content shows the new state, with nothing leaving"
    );

    composed.borrow_mut().clear();
    target.set(Item { id: 2, text: "c" });
    frame(&mut rule);
    let mut seen: Vec<u32> = composed.borrow().iter().map(|item| item.id).collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(
        seen,
        [1, 2],
        "another key: the old content leaves as the new comes"
    );
}

/// From the wide `B` to the narrow `A`, with slides across the container's
/// edge `towards` a direction.
fn across_the_edge(towards: SlideDirection, direction: LayoutDirection) -> Screen {
    let mut screen = Screen::with(
        move || slide_into_container(towards).together_with(slide_out_of_container(towards)),
        direction,
    );
    screen.target.set(Page::B);
    screen.frames(40);
    screen.target.set(Page::A);
    screen.frames(1);
    screen
}

#[test]
fn content_slides_into_the_container_from_past_its_far_edge() {
    let mut screen = across_the_edge(SlideDirection::Left, LayoutDirection::Ltr);
    let a = screen.shift(Page::A).expect("A comes in");
    screen.frames(5);
    let b = screen.shift(Page::B).expect("B goes out");
    assert!(
        a > Page::A.size().width && a <= 30.0,
        "A comes from past the 30-wide container's right edge, beyond its own width: {a}"
    );
    assert!(b < 0.0 && b > -30.0, "B heads past the left edge: {b}");
    screen.frames(40);
    assert_eq!(screen.shift(Page::A), Some(0.0));
    assert_eq!(screen.shift(Page::B), None);
}

#[test]
fn toward_the_start_in_a_right_to_left_layout_is_toward_the_right() {
    let mut screen = across_the_edge(SlideDirection::Start, LayoutDirection::Rtl);
    let a = screen.shift(Page::A).expect("A comes in");
    screen.frames(5);
    let b = screen.shift(Page::B).expect("B goes out");
    assert!(
        a < 0.0 && a >= -Page::A.size().width,
        "A comes from just past the left edge: {a}"
    );
    assert!(b > 0.0 && b < 30.0, "B heads past the right edge: {b}");
}

#[cranpose_ui::composable]
fn Tile(effects: Rc<Cell<usize>>) {
    cranpose_core::SideEffect(move || effects.set(effects.get() + 1));
    Box(
        Modifier::empty().size(Size::new(10.0, 20.0)),
        BoxSpec::default(),
        || {},
    );
}

#[cranpose_ui::composable]
fn Pages(target: MutableState<Page>, effects: Rc<Cell<usize>>) {
    AnimatedContent(
        target.get(),
        |_, _| slide(false),
        move |page: Page| match page {
            Page::A => {
                Box(
                    Modifier::empty().size(Page::A.size()),
                    BoxSpec::default(),
                    || {},
                );
            }
            Page::B => {
                let effects = Rc::clone(&effects);
                cranpose_ui::Row(
                    Modifier::empty(),
                    cranpose_ui::RowSpec::default(),
                    move || {
                        for _ in 0..3 {
                            Tile(Rc::clone(&effects));
                        }
                    },
                );
            }
        },
    );
}

#[test]
fn a_change_keeps_what_shows_until_content_composing_across_frames_is_complete() {
    let mut rule = ComposeTestRule::new();
    rule.composition()
        .set_pausable_budget(Some(std::time::Duration::ZERO));
    let target = MutableState::with_runtime(Page::A, rule.runtime_handle());
    let effects = Rc::new(Cell::new(0));
    let tile_effects = Rc::clone(&effects);
    rule.set_content(move || Pages(target, Rc::clone(&tile_effects)))
        .expect("compose");
    let mut screen = Screen {
        rule,
        target,
        runs: Rc::default(),
        a_created: Rc::default(),
        now: 0,
    };

    screen.target.set(Page::B);
    let mut frames = 0;
    loop {
        // A frame of the app shell: frame callbacks, then the scopes that
        // are invalid and the bodies that wait, then the layout.
        screen.now += FRAME;
        screen
            .rule
            .runtime_handle()
            .drain_frame_callbacks(screen.now);
        screen
            .rule
            .composition()
            .process_invalid_scopes()
            .expect("recompose");
        frames += 1;
        if screen.shift(Page::B).is_some() {
            break;
        }
        assert_eq!(screen.shift(Page::A), Some(0.0), "A shows at rest");
        assert_eq!(effects.get(), 0, "B's effects wait for all of B");
        assert!(frames < 10, "every frame composes more of B");
    }

    assert!(frames > 1, "B composed over several frames");
    assert_eq!(effects.get(), 3);
    screen.frames(40);
    assert_eq!(
        screen.shift(Page::B),
        Some(0.0),
        "B came in as a change does"
    );
    assert_eq!(screen.shift(Page::A), None);
}

#[test]
fn a_screen_composing_across_frames_keeps_the_frame_schedule_asking_until_it_completes() {
    let switch = Rc::new(Cell::new(None));
    let slot = Rc::clone(&switch);
    let effects = Rc::new(Cell::new(0));
    let tile_effects = Rc::clone(&effects);
    let mut rule = create_headless_robot_test(200, 200, move || {
        let open = rememberMutableStateOf(|| false);
        slot.set(Some(open));
        let tile_effects = Rc::clone(&tile_effects);
        cranpose_ui::Crossfade(open.get(), Default::default(), move |open: bool| {
            if open {
                for _ in 0..4 {
                    Tile(Rc::clone(&tile_effects));
                }
            }
        });
    });
    rule.wait_for_idle();
    rule.shell_mut()
        .set_pausable_budget(Some(std::time::Duration::ZERO));

    switch.get().expect("composed").set(true);
    let mut frames = 0;
    // A platform runs a frame while the schedule asks for one. The tiles'
    // effects run once all of the screen composed.
    while effects.get() < 4 {
        let schedule = rule.shell_mut().frame_schedule();
        assert!(
            schedule.needs_update || schedule.needs_frame,
            "the shell asks for frames while the screen composes"
        );
        rule.advance_time(FRAME);
        frames += 1;
        assert!(frames < 30, "every frame composes more of the screen");
    }

    assert!(frames > 2, "the screen composed over several frames");
}

#[cranpose_ui::composable]
fn Shown(shown: Rc<Cell<bool>>) {
    cranpose_core::DisposableEffect((), move |_| {
        shown.set(true);
        cranpose_core::DisposableEffectResult::new(move || shown.set(false))
    });
}

#[test]
fn a_screen_inside_a_measure_time_subcomposition_composes_across_frames() {
    let switch = Rc::new(Cell::new(None));
    let slot = Rc::clone(&switch);
    let effects = Rc::new(Cell::new(0));
    let tile_effects = Rc::clone(&effects);
    let old_shown = Rc::new(Cell::new(false));
    let old = Rc::clone(&old_shown);
    let mut rule = create_headless_robot_test(200, 200, move || {
        let open = rememberMutableStateOf(|| false);
        slot.set(Some(open));
        let tile_effects = Rc::clone(&tile_effects);
        let old = Rc::clone(&old);
        cranpose_ui::BoxWithConstraints(Modifier::empty().fill_max_size(), move |_| {
            let tile_effects = Rc::clone(&tile_effects);
            let old = Rc::clone(&old);
            cranpose_ui::Crossfade(open.get(), Default::default(), move |open: bool| {
                if open {
                    for _ in 0..4 {
                        Tile(Rc::clone(&tile_effects));
                    }
                } else {
                    Shown(Rc::clone(&old));
                }
            });
        });
    });
    rule.wait_for_idle();
    assert!(old_shown.get(), "the first screen shows");
    rule.shell_mut()
        .set_pausable_budget(Some(std::time::Duration::ZERO));

    switch.get().expect("composed").set(true);
    let mut frames = 0;
    // The screen composes in the slot's measure, inside the layout pass:
    // its bodies wait there as they do in the composition's own passes.
    while effects.get() < 4 {
        let schedule = rule.shell_mut().frame_schedule();
        assert!(
            schedule.needs_update || schedule.needs_frame,
            "the shell asks for frames while the screen composes"
        );
        assert!(
            old_shown.get(),
            "the first screen shows until the new one completes"
        );
        rule.advance_time(FRAME);
        frames += 1;
        assert!(frames < 30, "every frame composes more of the screen");
    }

    assert!(frames > 2, "the screen composed over several frames");
    for _ in 0..40 {
        rule.advance_time(FRAME);
    }
    assert!(
        !old_shown.get(),
        "the first screen leaves once the change ends"
    );
}
