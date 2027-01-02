//! What one undo takes back, as Compose groups edits.

use std::sync::Arc;

use cranpose_core::{DefaultScheduler, Runtime, snapshot_v2::take_mutable_snapshot};
use cranpose_foundation::text::{InputTransformation, TextFieldBuffer, TextFieldState, TextRange};

fn with_field(text: &str, test: impl FnOnce(TextFieldState)) {
    let _runtime = Runtime::new(Arc::new(DefaultScheduler));
    test(TextFieldState::new(text));
}

fn type_each(state: TextFieldState, text: &str) {
    for letter in text.chars() {
        state.edit(|buffer| buffer.insert(letter.encode_utf8(&mut [0; 4])));
    }
}

/// Every text that undo goes back to, the newest first.
fn undone_texts(state: TextFieldState) -> Vec<String> {
    std::iter::from_fn(|| state.undo().then(|| state.text())).collect()
}

/// An input method composes `text` in place of its composition so far.
fn compose(state: TextFieldState, text: &str) {
    state.edit(|buffer| {
        let target = buffer.composition().unwrap_or_else(|| buffer.selection());
        buffer.replace(target, text);
        let range = TextRange::new(target.min(), target.min() + text.len());
        buffer.set_composition((!text.is_empty()).then_some(range));
    });
}

#[test]
fn one_undo_takes_back_typing_in_any_script() {
    for typed in ["two words", "два слова", "\u{1F600}\u{1F601}", "二 語"] {
        with_field("> ", |state| {
            type_each(state, typed);
            assert_eq!(state.text(), format!("> {typed}"));
            assert_eq!(undone_texts(state), ["> "], "typed {typed}");
            assert!(state.redo(), "the typing can be made again");
            assert_eq!(state.text(), format!("> {typed}"));
            assert_eq!(state.selection(), TextRange::cursor(state.text().len()));
        });
    }
}

#[test]
fn typing_with_a_space_in_the_middle_of_a_text_is_one_step() {
    with_field("ab", |state| {
        state.edit(TextFieldBuffer::move_cursor_left);
        type_each(state, " x ");
        assert_eq!(state.text(), "a x b");
        assert_eq!(undone_texts(state), ["ab"]);
        assert_eq!(state.selection(), TextRange::cursor(1));
    });
}

#[test]
fn a_new_line_stands_alone() {
    with_field("", |state| {
        type_each(state, "one\ntwo");
        assert_eq!(undone_texts(state), ["one\n", "one", ""]);
    });
}

#[test]
fn deletes_join_in_one_direction_alone() {
    with_field("один two", |state| {
        for _ in 0..3 {
            state.edit(TextFieldBuffer::delete_before_cursor);
        }
        state.edit(TextFieldBuffer::place_cursor_at_start);
        for _ in 0..2 {
            state.edit(TextFieldBuffer::delete_after_cursor);
        }
        assert_eq!(state.text(), "ин ");
        assert!(state.undo());
        assert_eq!(state.text(), "один ");
        assert_eq!(state.selection(), TextRange::cursor(0));
        assert!(state.undo());
        assert_eq!(state.text(), "один two");
        assert_eq!(state.selection(), TextRange::cursor("один two".len()));
        assert!(!state.can_undo());
        assert!(state.redo() && state.redo());
        assert_eq!(state.text(), "ин ");
    });
}

#[test]
fn typing_and_deleting_are_steps_of_their_own() {
    with_field("", |state| {
        type_each(state, "abc");
        state.edit(TextFieldBuffer::delete_before_cursor);
        type_each(state, "d");
        assert_eq!(undone_texts(state), ["ab", "abc", ""]);
    });
}

#[test]
fn undo_gives_a_replaced_selection_back() {
    with_field("keep this word", |state| {
        state.edit(|buffer| buffer.select(TextRange::new(5, 9)));
        type_each(state, "x");
        type_each(state, "yz");
        assert_eq!(state.text(), "keep xyz word");
        assert!(state.undo());
        assert_eq!(state.text(), "keep x word");
        assert!(state.undo());
        assert_eq!(state.text(), "keep this word");
        assert_eq!(state.selection(), TextRange::new(5, 9));
    });
}

#[test]
fn a_composed_word_is_one_step_however_often_the_keyboard_replaces_it() {
    with_field("> ", |state| {
        for text in ["k", "ka", "か", "かn", "かな", "仮名", "仮名"] {
            compose(state, text);
        }
        // A desktop clears the composition and then commits the word.
        compose(state, "");
        state.edit(|buffer| buffer.insert("仮名"));
        assert_eq!(state.text(), "> 仮名");
        assert_eq!(undone_texts(state), ["> "]);
    });
}

#[test]
fn a_cleared_composition_leaves_no_step() {
    with_field("text", |state| {
        compose(state, "k");
        compose(state, "ka");
        compose(state, "");
        assert_eq!(state.text(), "text");
        assert!(!state.can_undo(), "nothing of the composition is left");
    });
}

#[test]
fn an_old_word_composed_again_is_a_step_of_its_own() {
    with_field("", |state| {
        compose(state, "hello");
        state.edit(|buffer| buffer.set_composition(None));
        // The caret comes back to the word, and the keyboard composes it again.
        state.edit(|buffer| buffer.set_composition(Some(TextRange::new(0, 5))));
        compose(state, "help");
        assert_eq!(undone_texts(state), ["hello", ""]);
    });
}

#[test]
fn undo_takes_back_what_an_input_transformation_made_of_the_typing() {
    let digits = InputTransformation::new(|_, buffer| {
        let kept: String = buffer.text().chars().filter(char::is_ascii_digit).collect();
        if kept != buffer.text() {
            let whole = TextRange::all(buffer.len());
            buffer.replace(whole, &kept);
        }
    });
    with_field("1", |state| {
        for typed in ["2", "x", "3"] {
            state.edit_as_user(Some(&digits), |buffer| buffer.insert(typed));
        }
        assert_eq!(state.text(), "123");
        assert_eq!(undone_texts(state), ["1"], "the rejected letter is no step");
    });
}

#[test]
fn a_hundred_steps_can_be_taken_back() {
    with_field("", |state| {
        for step in 0..130 {
            state.edit(|buffer| buffer.insert(&format!("{step};")));
            state.flush_undo_group();
        }
        let texts = undone_texts(state);
        assert_eq!(texts.len(), 100);
        assert!(
            texts.last().is_some_and(|text| text.ends_with("29;")),
            "the thirty oldest steps are gone"
        );
    });
}

#[test]
fn a_change_after_an_undo_drops_the_redo() {
    with_field("", |state| {
        type_each(state, "ab");
        assert!(state.undo());
        type_each(state, "c");
        assert!(!state.can_redo());
        assert_eq!(undone_texts(state), [""]);
    });
}

#[test]
fn undo_leaves_a_text_alone_that_lost_the_edit() {
    with_field("старт", |state| {
        let never_applied = take_mutable_snapshot(None, None);
        never_applied.enter(|| type_each(state, " и ещё"));
        assert_eq!(
            state.text(),
            "старт",
            "the edit stands in the snapshot alone"
        );
        assert!(!state.undo());
        assert_eq!(state.text(), "старт");
        type_each(state, "!");
        assert_eq!(undone_texts(state), ["старт"]);
    });
}
