// A foreground idle lock must see consumed input without counting frames or hover.
use std::{cell::Cell, rc::Rc};

use cranpose_ui::{Modifier, Text, TextStyle, observe_input_activity};

mod support;
use support::checking_shell;

#[test]
fn activity_stays_in_the_app_and_ends_with_the_subscription() {
    let make_shell = || {
        checking_shell(false, || {
            Text("Activity", Modifier::empty(), TextStyle::default());
        })
        .0
    };
    let mut shell = make_shell();
    let mut other = make_shell();
    let samples = Rc::new(Cell::new(0));
    let seen = Rc::clone(&samples);
    let observer = shell
        .app_context()
        .enter(|| observe_input_activity(move || seen.set(seen.get() + 1)));
    shell.update();
    let _: bool = shell.set_cursor(5.0, 6.0);
    let _: bool = other.on_paste("other app");
    assert_eq!(samples.get(), 0);

    let _: bool = shell.pointer_pressed();
    let _: bool = shell.set_cursor(7.0, 8.0);
    let _: bool = shell.pointer_released();
    let _: bool = shell.on_ime_preedit("a", None);
    let _: bool = shell.pointer_scrolled(0.0, 1.0);
    assert_eq!(samples.get(), 5);

    drop(observer);
    let _: bool = shell.on_paste("after drop");
    assert_eq!(samples.get(), 5);
}
