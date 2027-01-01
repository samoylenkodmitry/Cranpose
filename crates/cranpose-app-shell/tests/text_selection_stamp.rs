// The stamp of a surface's text selection changes with the text and the
// selection of its focused field and of its read-only container in use, and
// stays equal through an event that changes neither.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::{AppShell, Key, KeyEvent, KeyEventType, Modifiers};
use cranpose_core::remember;
use cranpose_ui::{
    BasicTextField, Column, ColumnSpec, Modifier, Text, TextFieldState, TextRange, TextStyle,
    widgets::{SelectionContainer, local_selection_registrar},
};

mod support;
use support::{CheckingRenderer, checking_shell};

type Slot<T> = Rc<RefCell<Option<T>>>;

fn press(shell: &mut AppShell<CheckingRenderer>, key: Key, text: &str) {
    for event_type in [KeyEventType::KeyDown, KeyEventType::KeyUp] {
        let _: bool = shell.on_key_event(&KeyEvent::new(key, text, Modifiers::NONE, event_type));
    }
}

#[test]
fn the_stamp_follows_what_a_person_selects_and_types() {
    let (field, container) = (Slot::default(), Slot::default());
    let (field_slot, container_slot) = (Rc::clone(&field), Rc::clone(&container));
    let (mut shell, _) = checking_shell(false, move || {
        let (field_slot, container_slot) = (Rc::clone(&field_slot), Rc::clone(&container_slot));
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            let state = remember(|| TextFieldState::new("first second")).with(|state| *state);
            *field_slot.borrow_mut() = Some(state);
            BasicTextField(
                state,
                Modifier::empty().size_points(200.0, 30.0),
                TextStyle::default(),
            );
            let container_slot = Rc::clone(&container_slot);
            SelectionContainer(Modifier::empty(), move || {
                *container_slot.borrow_mut() = local_selection_registrar().current();
                Text("prose to copy", Modifier::empty(), TextStyle::default());
            });
        });
    });
    shell.update();
    let field: TextFieldState = field.borrow().expect("the field composed");
    let container = container.borrow().clone().expect("the container composed");
    let unfocused = shell.primary().text_selection_stamp();

    shell.set_cursor(20.0, 10.0);
    shell.pointer_pressed();
    shell.pointer_released();
    shell.update();
    let focused = shell.primary().text_selection_stamp();
    assert_ne!(unfocused, focused, "a field took the focus");

    press(&mut shell, Key::ShiftLeft, "");
    assert_eq!(
        focused,
        shell.primary().text_selection_stamp(),
        "a shift press alone selects and types nothing"
    );

    shell
        .app_context()
        .enter(|| field.set_selection(TextRange::new(0, 5)));
    let first_word = shell.primary().text_selection_stamp();
    assert_ne!(focused, first_word, "the field selected a word");

    press(&mut shell, Key::X, "x");
    let typed = shell.primary().text_selection_stamp();
    assert_ne!(first_word, typed, "typing replaced the word");
    assert!(
        shell.primary().ime_field_can_undo(),
        "an edit menu can undo what was typed"
    );
    assert!(
        !shell.primary().ime_field_can_redo(),
        "nothing was undone yet"
    );

    shell
        .app_context()
        .enter(|| container.select(TextRange::new(0, 5)));
    let prose = shell.primary().text_selection_stamp();
    assert_ne!(typed, prose, "the read-only text selected a word");
    assert_eq!(
        prose,
        shell.primary().text_selection_stamp(),
        "a second read without an event in between is equal"
    );

    shell
        .app_context()
        .enter(|| container.select(TextRange::new(0, 8)));
    assert_ne!(
        prose,
        shell.primary().text_selection_stamp(),
        "the read-only selection grew"
    );
}
