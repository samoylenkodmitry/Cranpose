// Modules that stay as they are, and the program that a build runs.

mod common;

use std::{fs, path::Path, process::Command};

use common::{marks, moved, ordered};
use cranpose_first_screen_code::{Error, mark_blocks, move_branches, order_functions};

// A module with a branch that is worth a move, `constant` in it and `more`
// beside its function.
fn module(constant: i32, more: &str) -> Vec<u8> {
    let step = format!(
        "(local.set $a (i32.add (i32.mul (local.get $a) (i32.const 1103515245)) (i32.const {constant})))"
    );
    let text = format!(
        "(module (func (export \"run\") (param $a i32) (param i32) (result i64)
           (if (local.get $a) (then {})) (i64.extend_i32_s (local.get $a))) {more})",
        step.repeat(8)
    );
    wat::parse_str(&text).expect("the module's text")
}

#[test]
fn marks_of_another_module_move_nothing() {
    let marks = marks(&module(1, ""), &[(0, 0)]);
    assert!(matches!(
        move_branches(&module(2, ""), &marks),
        Err(Error::OtherModule)
    ));
    assert!(matches!(
        move_branches(&module(1, ""), &[]),
        Err(Error::OtherModule)
    ));
}

#[test]
fn a_module_with_offsets_into_its_code_stays() {
    for name in [
        ".debug_info",
        "metadata.code.branch_hint",
        "sourceMappingURL",
    ] {
        let own = module(1, &format!("(@custom \"{name}\" \"offsets\")"));
        assert!(matches!(mark_blocks(&own), Err(Error::CodeOffsets(of)) if of == name));
        assert!(matches!(order_functions(&own), Err(Error::CodeOffsets(of)) if of == name));
    }
}

#[test]
fn a_function_with_a_tail_call_stays_beside_one_that_moves() {
    let tail = "(func $tail (param $a i32) (result i32) (if (local.get $a) (then (return_call $tail (i32.const 0)))) (i32.const 1))";
    assert_eq!(moved(&module(1, tail), &[(0, 0)]).branches, 1);
}

#[test]
fn a_module_with_data_and_memories_of_its_own_is_marked_beside_them() {
    let own = "(memory (export \"memory\") 1) (memory 1) (data (i32.const 0) \"own\") (data $later \"later\")
        (func (memory.init $later (i32.const 0) (i32.const 0) (i32.const 1)))";
    assert_eq!(moved(&module(1, own), &[(0, 0)]).branches, 1);
}

fn program(arguments: &[&Path]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_cranpose-first-screen-code"))
        .args(arguments)
        .output()
        .expect("the program runs");
    assert!(output.status.success(), "{arguments:?}: {output:?}");
    String::from_utf8(output.stdout).expect("text")
}

#[test]
fn the_program_orders_functions_without_marks() {
    let dir = tempfile::tempdir().expect("a directory");
    let page = dir.path().join("page.wasm");
    let [wasm, with_offsets] =
        ["(func)", "(@custom \".debug_line\" \"offsets\")"].map(|own| module(1, own));
    for (module, kept, told) in [
        (
            &wasm,
            ordered(&wasm),
            "put functions that are alike together",
        ),
        (&with_offsets, with_offsets.clone(), "stays as it is"),
    ] {
        fs::write(&page, module).expect("the module");
        assert!(program(&["order".as_ref(), &page]).contains(told));
        assert_eq!(fs::read(&page).expect("the module"), kept);
    }
}

#[test]
fn the_program_moves_with_marks_and_leaves_the_module_without_them() {
    let dir = tempfile::tempdir().expect("a directory");
    let [page, marked, recorded] =
        ["page.wasm", "marked.wasm", "marks.bin"].map(|name| dir.path().join(name));
    let wasm = module(1, "");
    fs::write(&page, &wasm).expect("the module");
    let program = |step: &str, other: &Path| program(&[step.as_ref(), &page, other]);
    program("mark", &marked);
    assert_eq!(
        fs::read(&marked).expect("the copy"),
        mark_blocks(&wasm).expect("a marked copy")
    );

    assert!(program("move", &recorded).contains("stays as it is: no marks"));
    fs::write(&recorded, marks(&module(2, ""), &[(0, 0)])).expect("stale marks");
    assert!(
        program("move", &recorded).contains("stays as it is: the marks belong to another module")
    );
    assert_eq!(fs::read(&page).expect("the module"), wasm);

    fs::write(&recorded, marks(&wasm, &[(0, 0)])).expect("marks");
    assert!(program("move", &recorded).contains("moved 1 branches"));
    assert_eq!(
        fs::read(&page).expect("the module"),
        moved(&wasm, &[(0, 0)]).wasm
    );
}
