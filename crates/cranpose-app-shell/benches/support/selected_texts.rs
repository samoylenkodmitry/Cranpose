// 256 texts of one selection container, whose selection ends one character
// further in every other frame, as while a person drags it.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{SideEffect, rememberMutableStateOf, with_key};
use cranpose_macros::composable;
use cranpose_ui::{
    Column, ColumnSpec, Modifier, Text, TextRange, TextStyle,
    widgets::{SelectionContainer, local_selection_registrar},
};

use super::StepHandle;

const TEXTS: usize = 256;

#[composable]
pub(super) fn SelectedTextsRoot(handle: Rc<StepHandle>) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    let registrar = cranpose_core::remember(|| Rc::new(RefCell::new(None))).with(Rc::clone);
    let shown = Rc::clone(&registrar);
    SelectionContainer(Modifier::empty(), move || {
        *shown.borrow_mut() = local_selection_registrar().current();
        Column(Modifier::empty(), ColumnSpec::default(), || {
            for index in 0..TEXTS {
                with_key(&index, || {
                    Text(
                        format!("Line {index} of a log"),
                        Modifier::empty(),
                        TextStyle::default(),
                    );
                });
            }
        });
    });
    let end = TEXTS * 8 + step.get() % 2;
    SideEffect(move || {
        let registrar = registrar.borrow().clone();
        registrar
            .expect("the container composed")
            .select(TextRange::new(3, end));
    });
}
