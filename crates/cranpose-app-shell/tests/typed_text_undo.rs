// What one undo takes back of text that came through the shell's keyboard
// calls: an input method's words join the typing, pasted text stands alone.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::remember;
use cranpose_ui::{BasicTextField, Modifier, TextFieldState, TextStyle};

mod support;
use support::{CheckingRenderer, checking_shell};

fn focused_field(text: &'static str) -> (AppShell<CheckingRenderer>, TextFieldState) {
    let slot: Rc<RefCell<Option<TextFieldState>>> = Rc::default();
    let composed = Rc::clone(&slot);
    let (mut shell, _) = checking_shell(false, move || {
        let state = remember(|| TextFieldState::new(text)).with(|state| *state);
        *composed.borrow_mut() = Some(state);
        BasicTextField(
            state,
            Modifier::empty().size_points(300.0, 30.0),
            TextStyle::default(),
        );
    });
    shell.update();
    let state = slot.borrow().expect("the field composed");
    shell.set_cursor(290.0, 10.0);
    shell.pointer_pressed();
    shell.pointer_released();
    shell.update();
    (shell, state)
}

fn undone_texts(shell: &AppShell<CheckingRenderer>, state: TextFieldState) -> Vec<String> {
    shell
        .app_context()
        .enter(|| std::iter::from_fn(|| state.undo().then(|| state.text())).collect())
}

#[test]
fn committed_words_join_the_typing_and_pasted_text_stands_alone() {
    let (mut shell, state) = focused_field("> ");
    for word in ["первое", " второе"] {
        let mut composed = String::new();
        for letter in word.chars() {
            composed.push(letter);
            assert!(shell.on_ime_preedit(&composed, None));
        }
        assert!(shell.on_ime_commit(word));
        assert_eq!(state.composition(), None, "the commit ends the composition");
    }
    assert!(shell.on_paste(" вставка"));
    assert!(shell.on_ime_commit("!"));
    assert_eq!(state.text(), "> первое второе вставка!");
    assert_eq!(
        undone_texts(&shell, state),
        ["> первое второе вставка", "> первое второе", "> "]
    );
}

#[test]
fn a_commit_replaces_the_composition_or_the_selection_and_a_replace_its_range() {
    let (mut shell, state) = focused_field("one two");
    assert!(shell.on_ime_set_selection(0, 3));
    assert!(shell.on_ime_commit("1"));
    assert_eq!(state.text(), "1 two");
    assert!(shell.on_ime_preedit("st", None));
    assert!(shell.on_ime_commit("."));
    assert_eq!(state.text(), "1. two");
    // An offset inside a letter moves to its start.
    assert!(shell.on_ime_replace(3, 6, "два"));
    assert!(shell.on_ime_replace(4, 7, "2"));
    assert_eq!(state.text(), "1. 2а");
    assert_eq!(state.selection().start, "1. 2".len());
}
