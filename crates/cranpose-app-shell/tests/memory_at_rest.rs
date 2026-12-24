// A screen that showed hundreds of nodes and hid them again holds, once its
// frames come to rest, about the scene heap of a screen that never showed
// them.

use std::{cell::RefCell, rc::Rc, time::Duration};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, Modifier, Row, RowSpec};
use cranpose_ui_graphics::Color;
use web_time::Instant;

mod support;
use support::{CheckingRenderer, checking_shell};

const ROWS: usize = 24;
const PER_ROW: usize = 30;

type Shown = Rc<RefCell<Option<MutableState<bool>>>>;

// A bar above a wall of boxes, shown while `shown` holds.
#[composable]
fn Wall(captured: Shown, first: bool) {
    let shown = rememberMutableStateOf(|| first);
    *captured.borrow_mut() = Some(shown);
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        Box(
            Modifier::empty()
                .size_points(4.0, 2.0)
                .background(Color::BLACK),
            BoxSpec::default(),
            || {},
        );
        if shown.get() {
            for _ in 0..ROWS {
                Row(Modifier::empty(), RowSpec::default(), || {
                    for _ in 0..PER_ROW {
                        Box(
                            Modifier::empty()
                                .size_points(3.0, 3.0)
                                .background(Color::WHITE),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                });
            }
        }
    });
}

// The shell of a wall shown first when `first` holds, after it hides the
// boxes and comes to rest; `hidden` reads it once the boxes hid.
#[expect(
    clippy::disallowed_methods,
    reason = "the test waits out the shell's rest as its platform does"
)]
fn rested(
    first: bool,
    hidden: impl FnOnce(&mut AppShell<CheckingRenderer>),
) -> AppShell<CheckingRenderer> {
    let captured: Shown = Rc::new(RefCell::new(None));
    let (mut shell, _) = checking_shell(false, {
        let captured = Rc::clone(&captured);
        move || Wall(Rc::clone(&captured), first)
    });
    shell.update();
    let shown = (*captured.borrow()).expect("the wall is composed");
    shown.set(false);
    shell.update();
    hidden(&mut shell);
    // The platform wakes the resting shell at the time of its trim.
    let due = (shell.frame_schedule().next_deadline).expect("a resting shell trims later");
    std::thread::sleep(due.saturating_duration_since(Instant::now()));
    assert!(
        shell.frame_schedule().needs_update,
        "the time of the trim asks for an update"
    );
    assert!(
        shell.needs_update() && shell.needs_update_without_frame(),
        "a loop that updates on either check, as Android's does, runs the trim"
    );
    shell.update();
    assert!(
        shell.frame_schedule().is_idle() && !shell.needs_update_without_frame(),
        "the trimmed shell asks for nothing"
    );
    shell
}

// The scene heap of a wall shown first when `first` holds, at rest.
fn heap_at_rest(first: bool) -> usize {
    rested(first, |_| {}).primary().scene().store().heap_bytes()
}

#[test]
fn a_wall_shown_and_hidden_holds_at_rest_the_heap_of_one_never_shown() {
    let shown = heap_at_rest(true);
    let never = heap_at_rest(false);
    assert!(
        shown * 100 <= never * 110,
        "the wall shown and hidden holds {shown} bytes, one never shown {never}"
    );
}

// The shell reads its pools through its leak statistics, which the
// workspace's test builds turn on.
#[cfg(feature = "test-support")]
#[test]
fn a_wall_shown_and_hidden_keeps_no_removed_node_at_rest() {
    let pooled = |shell: &mut AppShell<CheckingRenderer>| {
        shell
            .debug_runtime_leak_stats()
            .applier_stats
            .recycled_node_count
    };
    let mut hidden = 0;
    let mut shell = rested(true, |shell| hidden = pooled(shell));
    assert!(
        hidden >= ROWS * PER_ROW,
        "the recycle pools keep the hidden boxes until the rest: {hidden}"
    );
    assert_eq!(pooled(&mut shell), 0, "the trim at rest lets them go");
}

#[cfg(feature = "test-support")]
#[test]
fn trim_for_memory_pressure_drops_recycled_nodes_immediately() {
    let captured: Shown = Rc::new(RefCell::new(None));
    let (mut shell, _) = checking_shell(false, {
        let captured = Rc::clone(&captured);
        move || Wall(Rc::clone(&captured), true)
    });
    shell.update();
    let shown = (*captured.borrow()).expect("the wall is composed");
    shown.set(false);
    shell.update();
    let before = shell
        .debug_runtime_leak_stats()
        .applier_stats
        .recycled_node_count;
    assert!(
        before >= ROWS * PER_ROW,
        "hidden boxes stay pooled before trim: {before}"
    );
    shell.trim_for_memory_pressure();
    assert_eq!(
        shell
            .debug_runtime_leak_stats()
            .applier_stats
            .recycled_node_count,
        0,
        "memory-pressure trim releases pooled nodes at once"
    );
    assert!(
        shell.frame_schedule().is_idle() && !shell.needs_update_without_frame(),
        "memory-pressure trim clears the pending rest timer"
    );
}

#[expect(
    clippy::disallowed_methods,
    reason = "the test waits out the shell's rest as its platform does"
)]
#[test]
fn set_viewport_after_rest_keeps_unread_scene_journal_across_next_update() {
    let (mut shell, _) = checking_shell(false, || {
        Column(
            Modifier::empty().fill_max_size().background(Color::BLACK),
            ColumnSpec::default(),
            || {},
        );
    });
    shell.update();
    let seen = shell.primary().scene().store().version();
    if let Some(due) = shell.frame_schedule().next_deadline {
        std::thread::sleep(
            due.saturating_duration_since(Instant::now()) + Duration::from_millis(5),
        );
    }
    assert!(
        shell.frame_schedule().needs_update,
        "initial rest deadline elapsed before resize"
    );

    shell.set_viewport(360.0, 280.0);
    shell.update();
    assert!(
        !matches!(
            shell.primary().scene().store().changes_since(Some(seen)),
            cranpose_render_common::scene_store::JournalRead::Lost
        ),
        "update after viewport resize must keep unread resize journal entries"
    );
    assert!(
        !shell.frame_schedule().needs_update,
        "viewport resize restarts the rest window instead of leaving a trim due"
    );

    let next_due = shell
        .frame_schedule()
        .next_deadline
        .expect("resized shell still schedules a trim once it rests");
    std::thread::sleep(
        next_due.saturating_duration_since(Instant::now()) + Duration::from_millis(5),
    );
    shell.update();
    assert!(
        shell.frame_schedule().is_idle() && !shell.needs_update_without_frame(),
        "shell trims cleanly once the post-resize rest finishes"
    );
}

#[test]
fn set_viewport_after_synthetic_clock_advance_keeps_unread_scene_journal() {
    let (mut shell, _) = checking_shell(false, || {
        Column(
            Modifier::empty().fill_max_size().background(Color::BLACK),
            ColumnSpec::default(),
            || {},
        );
    });
    // Past the time of the machine, at which the first rest began.
    shell.update_after_frame_interval(Duration::from_millis(16));
    shell.update_after_exact_interval(Duration::from_millis(600));
    assert!(
        shell.frame_schedule().is_idle(),
        "synthetic frame clock advances past the initial rest and trims"
    );
    let seen = shell.primary().scene().store().version();

    shell.set_viewport(360.0, 280.0);
    shell.update_after_exact_interval(Duration::from_millis(16));
    assert!(
        !matches!(
            shell.primary().scene().store().changes_since(Some(seen)),
            cranpose_render_common::scene_store::JournalRead::Lost
        ),
        "synthetic update right after resize must keep unread resize journal entries"
    );

    shell.update_after_exact_interval(Duration::from_millis(500));
    assert!(
        shell.frame_schedule().is_idle() && !shell.needs_update_without_frame(),
        "synthetic frame clock trims once the post-resize rest finishes"
    );
}

#[test]
fn alternating_frame_clock_and_update_without_frame_keeps_unread_scene_journal() {
    let captured: Shown = Rc::new(RefCell::new(None));
    let (mut shell, _) = checking_shell(false, {
        let captured = Rc::clone(&captured);
        move || {
            let dark = rememberMutableStateOf(|| true);
            *captured.borrow_mut() = Some(dark);
            let color = if dark.value() {
                Color::BLACK
            } else {
                Color::WHITE
            };
            Column(
                Modifier::empty().fill_max_size().background(color),
                ColumnSpec::default(),
                || {},
            );
        }
    });
    let dark = captured.borrow().expect("state initialized during build");

    // Past the time of the machine, at which the first rest began.
    shell.update_after_frame_interval(Duration::from_millis(16));
    shell.update_after_exact_interval(Duration::from_millis(600));
    assert!(
        shell.frame_schedule().is_idle(),
        "synthetic frame clock finishes the initial rest"
    );

    let before_wall_change = shell.primary().scene().store().version();
    dark.set(false);
    let wall_res = shell.update_without_frame();
    assert!(wall_res.visual_changed, "state flip changes the scene");
    assert!(
        !shell.needs_update() && !shell.needs_update_without_frame(),
        "wall-clock visual update keeps the rest window open past the frame clock"
    );
    shell.update_after_exact_interval(Duration::from_millis(16));
    assert!(
        !matches!(
            shell
                .primary()
                .scene()
                .store()
                .changes_since(Some(before_wall_change)),
            cranpose_render_common::scene_store::JournalRead::Lost
        ),
        "frame-clock update after update_without_frame must keep unread journal entries"
    );

    let before_frame_change = shell.primary().scene().store().version();
    dark.set(true);
    let frame_res = shell.update_after_exact_interval(Duration::from_millis(200));
    assert!(
        frame_res.visual_changed,
        "second state flip changes the scene"
    );
    shell.update_without_frame();
    assert!(
        !matches!(
            shell
                .primary()
                .scene()
                .store()
                .changes_since(Some(before_frame_change)),
            cranpose_render_common::scene_store::JournalRead::Lost
        ),
        "update_without_frame after frame-clock change must keep unread journal entries"
    );

    shell.update_after_exact_interval(Duration::from_millis(400));
    assert!(
        !shell.needs_update_without_frame() && !shell.frame_schedule().needs_update,
        "scheduling guards stay false before the 500 ms rest elapses"
    );

    shell.dispatch_frame_at(Instant::now() + Duration::from_secs(2));
    assert!(
        shell.needs_update()
            && shell.needs_update_without_frame()
            && shell.frame_schedule().needs_update,
        "scheduling guards observe expiry once the frame clock passes the deadline"
    );
    shell.update_without_frame();
    assert!(
        shell.frame_schedule().is_idle() && !shell.needs_update_without_frame(),
        "update_without_frame trims once the shared monotonic clock passes the deadline"
    );
}

#[expect(
    clippy::disallowed_methods,
    reason = "the test waits out the shell's rest as its platform does"
)]
#[test]
fn wall_clock_trim_fires_when_frame_time_trails_deadline() {
    let (mut shell, _) = checking_shell(false, || {
        Column(
            Modifier::empty().fill_max_size().background(Color::BLACK),
            ColumnSpec::default(),
            || {},
        );
    });
    shell.update_at_frame_time_nanos(1);
    let due = shell
        .frame_schedule()
        .next_deadline
        .expect("a still shell schedules a trim deadline");
    std::thread::sleep(due.saturating_duration_since(Instant::now()));
    // Tick directly without querying `frame_schedule()` first so the test does
    // not advance the shared monotonic clock before `update_at_frame_time_nanos`.
    shell.update_at_frame_time_nanos(16_000_001);
    assert!(
        shell.frame_schedule().is_idle()
            && !shell.needs_update()
            && !shell.needs_update_without_frame(),
        "trimmed host sleeps even when tick frame_time trails the wall-clock deadline"
    );
}
