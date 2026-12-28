// An app selects text in a `SelectionContainer` by a range of the
// container's text, through the public shell.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_testing::robot::TestRenderer;
use cranpose_ui::{
    Column, ColumnSpec, Modifier, Text, TextRange, TextStyle,
    selection_container::SelectionRegistrar,
    widgets::{SelectionContainer, local_selection_registrar},
};

type Seen = Rc<RefCell<Option<SelectionRegistrar>>>;

// A container showing `texts` one under another, which reports its
// registrar to `seen`.
fn container(texts: &'static [&'static str], seen: Seen) {
    SelectionContainer(Modifier::empty(), move || {
        *seen.borrow_mut() = local_selection_registrar().current();
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            for text in texts {
                Text(*text, Modifier::empty(), TextStyle::default());
            }
        });
    });
}

// Composes `content` and lays it out once.
fn shown(content: impl FnMut() + 'static) -> AppShell<TestRenderer> {
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        content,
    );
    shell.set_viewport(400.0, 300.0);
    shell.set_buffer_size(400, 300);
    shell.update_at_frame_time_nanos(16_000_000);
    shell
}

// The registrar of a container showing `texts`, with the shell that keeps
// it composed.
fn registrar(texts: &'static [&'static str]) -> (AppShell<TestRenderer>, SelectionRegistrar) {
    let seen = Seen::default();
    let reported = Rc::clone(&seen);
    let shell = shown(move || container(texts, Rc::clone(&reported)));
    let registrar = seen
        .borrow()
        .clone()
        .expect("the container reported its registrar");
    (shell, registrar)
}

#[test]
fn a_range_of_the_container_text_selects_across_its_texts() {
    let (_shell, registrar) = registrar(&["First line", "Second"]);
    assert_eq!(registrar.text(), "First line\nSecond");
    registrar.select(TextRange::new(6, 14));
    assert_eq!(registrar.selected_text(), "line\nSec");
}

#[test]
fn a_backward_range_selects_the_same_text_from_its_end() {
    let (_shell, registrar) = registrar(&["First line", "Second"]);
    registrar.select(TextRange::new(14, 6));
    assert_eq!(registrar.selected_text(), "line\nSec");
    let selection = registrar.selection().expect("the range selected");
    assert_eq!(
        (selection.anchor.offset, selection.focus.offset),
        (3, 6),
        "the selection starts after \"Sec\" and ends before \"line\""
    );
}

#[test]
fn offsets_inside_characters_and_past_the_end_select_whole_characters() {
    let (_shell, registrar) = registrar(&["日本語", "мир"]);
    registrar.select(TextRange::new(1, 11));
    assert_eq!(
        registrar.selected_text(),
        "日本語",
        "both ends move to the start of the character they fall inside"
    );
    registrar.select(TextRange::new(4, 1_000));
    assert_eq!(registrar.selected_text(), "本語\nмир");
}

#[test]
fn a_selection_made_in_one_container_clears_the_other() {
    let (first, second) = (Seen::default(), Seen::default());
    let reported = (Rc::clone(&first), Rc::clone(&second));
    let _shell = shown(move || {
        let (first, second) = (Rc::clone(&reported.0), Rc::clone(&reported.1));
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            container(&["Upper words"], Rc::clone(&first));
            container(&["Lower words"], Rc::clone(&second));
        });
    });
    let (first, second) = (
        first
            .borrow()
            .clone()
            .expect("the upper container reported"),
        second
            .borrow()
            .clone()
            .expect("the lower container reported"),
    );
    first.select(TextRange::new(0, 5));
    assert_eq!(first.selected_text(), "Upper");
    second.select(TextRange::new(6, 11));
    assert_eq!(second.selected_text(), "words");
    assert_eq!(first.selection(), None, "the window holds one selection");
}

fn hold_word(robot: &mut cranpose_testing::robot::RobotTestRule<TestRenderer>, text: &str) {
    let point = robot.find_by_text(text).center().expect("word");
    robot
        .shell_mut()
        .set_pointer_source(cranpose_foundation::PointerSource::Touch);
    robot.mouse_move(point.x, point.y);
    robot.mouse_down();
    robot.advance_time(16_000_000);
    robot.advance_time(600_000_000);
    robot.mouse_up();
    robot.wait_for_motion();
}

#[test]
fn a_second_touch_selection_replaces_the_first_menu_and_highlight() {
    let first = Seen::default();
    let second = Seen::default();
    let (a, b) = (Rc::clone(&first), Rc::clone(&second));
    let mut robot = cranpose_testing::robot::create_headless_robot_test(360, 560, move || {
        let (a, b) = (Rc::clone(&a), Rc::clone(&b));
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            cranpose_ui::Spacer(Modifier::empty().height(115.0));
            container(&["alpha"], Rc::clone(&a));
            cranpose_ui::Spacer(Modifier::empty().height(160.0));
            container(&["bravo"], Rc::clone(&b));
        });
    });
    hold_word(&mut robot, "alpha");
    assert_eq!(
        first.borrow().as_ref().expect("first").selected_text(),
        "alpha"
    );
    let top = robot.find_by_text("Copy").center().expect("first menu");
    hold_word(&mut robot, "bravo");
    assert_eq!(
        second.borrow().as_ref().expect("second").selected_text(),
        "bravo"
    );
    assert!(
        first
            .borrow()
            .as_ref()
            .expect("first")
            .selection()
            .is_none()
    );
    assert!(robot.find_by_text("Copy").center().expect("second menu").y > top.y);
    assert!(robot.find_by_text("Copy").click());
    robot.wait_for_motion();
    assert!(!robot.find_by_text("Copy").exists());
}

#[test]
fn selection_container_releases_the_menu_when_an_editor_takes_focus() {
    let first = Seen::default();
    let a = Rc::clone(&first);
    let mut robot = cranpose_testing::robot::create_headless_robot_test(360, 560, move || {
        let a = Rc::clone(&a);
        let field =
            cranpose_core::remember(|| cranpose_ui::TextFieldState::new("editor")).with(|s| *s);
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            cranpose_ui::Spacer(Modifier::empty().height(115.0));
            container(&["alpha"], Rc::clone(&a));
            cranpose_ui::Spacer(Modifier::empty().height(160.0));
            cranpose_ui::BasicTextField(
                field,
                Modifier::empty().width(240.0).test_tag("editor"),
                TextStyle::default(),
            );
        });
    });
    hold_word(&mut robot, "alpha");
    robot.find_by_text("Copy").assert_exists();
    assert!(robot.find_by_tag("editor").click());
    robot.wait_for_motion();
    assert!(robot.shell_mut().ime_editor_state().is_some());
    assert!(
        first
            .borrow()
            .as_ref()
            .expect("first")
            .selection()
            .is_none()
    );
    assert!(!robot.find_by_text("Copy").exists());
}

#[test]
fn selection_container_custom_action_receives_the_word_and_dismisses() {
    use cranpose_ui::widgets::{SelectionContainerWithActions, TextMenuItem};
    let selected = Rc::new(RefCell::new(None));
    let observed = Rc::clone(&selected);
    let mut robot = cranpose_testing::robot::create_headless_robot_test(360, 560, move || {
        let observed = Rc::clone(&observed);
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            cranpose_ui::Spacer(Modifier::empty().height(130.0));
            let observed = Rc::clone(&observed);
            SelectionContainerWithActions(
                Modifier::empty(),
                move |selection| {
                    let observed = Rc::clone(&observed);
                    vec![TextMenuItem::new("Quote", move || {
                        *observed.borrow_mut() =
                            Some((selection.anchor.offset, selection.focus.offset));
                    })]
                },
                || {
                    Text("a цитата b", Modifier::empty(), TextStyle::default());
                },
            );
        });
    });
    hold_word(&mut robot, "a цитата b");
    robot.find_by_text("Copy").assert_exists();
    assert!(robot.find_by_text("Quote").click());
    robot.wait_for_motion();
    assert_eq!(*selected.borrow(), Some(("a ".len(), "a цитата".len())));
    assert!(!robot.find_by_text("Copy").exists());
    assert!(!robot.find_by_text("Quote").exists());
}

#[test]
fn a_long_press_selects_clickable_text_without_opening_it_or_its_parent() {
    let clicks = Rc::new(std::cell::Cell::new(0));
    let seen = Rc::clone(&clicks);
    let mut robot = cranpose_testing::robot::create_headless_robot_test(360, 560, move || {
        let parent = Rc::clone(&seen);
        let link = Rc::clone(&seen);
        Column(
            Modifier::empty().clickable(move |_| parent.set(parent.get() + 1)),
            ColumnSpec::default(),
            move || {
                cranpose_ui::Spacer(Modifier::empty().height(130.0));
                let link = Rc::clone(&link);
                SelectionContainer(Modifier::empty(), move || {
                    let link = Rc::clone(&link);
                    cranpose_ui::widgets::ClickableText(
                        "select this link",
                        Modifier::empty(),
                        TextStyle::default(),
                        move |_| link.set(link.get() + 1),
                    );
                    SelectionContainer(Modifier::empty(), || {
                        Text("plain body", Modifier::empty(), TextStyle::default());
                    });
                });
            },
        );
    });
    hold_word(&mut robot, "plain body");
    robot.find_by_text("Copy").assert_exists();
    assert_eq!(clicks.get(), 0);
    hold_word(&mut robot, "select this link");
    robot.find_by_text("Copy").assert_exists();
    assert_eq!(clicks.get(), 0);
}
