// Modules with their functions in another order.

mod common;

use std::collections::BTreeMap;

use common::ordered;
use cranpose_first_screen_code::{Error, order_functions};
use wasmparser::{KnownCustom, Name, Parser, Payload};

// The functions of `texts` in one module, with `more` beside them.
fn module(texts: impl IntoIterator<Item = String>, more: &str) -> Vec<u8> {
    let functions: String = texts.into_iter().collect();
    wat::parse_str(format!("(module {more} {functions})")).expect("the module's text")
}

// A function that steps its input with `constants`. `place` is its last one.
fn steps(name: &str, constants: impl IntoIterator<Item = u32>, place: u32) -> String {
    let step = |constant| format!("(i32.const {constant}) i32.add (i32.const {constant}) i32.mul ");
    let steps: String = constants.into_iter().map(step).collect();
    format!(
        "(func ${name} (param $a i32) (result i32) local.get $a {steps} (i32.const {place}) i32.add)"
    )
}

// Numbers that share no runs of bytes, from `seed` on.
fn numbers(seed: u32) -> impl Iterator<Item = u32> {
    std::iter::successors(Some(seed), |last| {
        Some(last.wrapping_mul(1_664_525).wrapping_add(1_013_904_223))
    })
}

#[test]
fn a_module_does_the_same_work_in_another_order() {
    let functions = (0..40).map(|place| {
        let constants = numbers(u32::from(place % 2 == 0)).take(if place % 3 == 0 { 5 } else { 6 });
        steps(&format!("f{place}"), constants, place)
    });
    let more = "(import \"host\" \"twice\" (func $twice (param i32) (result i32)))
        (type $step (func (param i32) (result i32)))
        (memory (export \"memory\") 1)
        (table $steps 6 funcref)
        (elem (table $steps) (i32.const 0) func $f0 $f1 $f2 $twice $f39)
        (global $last (ref func) (ref.func $f7))
        (func $first (i32.store (i32.const 8) (call $f3 (i32.const 5))))
        (start $first)
        (func (export \"run\") (param $a i32) (param $b i32) (result i64)
            (table.set $steps (i32.const 5) (global.get $last))
            (i32.store (i32.const 0) (call $twice (call $f11 (local.get $a))))
            (i64.extend_i32_s (call_indirect $steps (type $step)
                (call $f20 (local.get $b)) (local.get $a))))";
    ordered(&module(functions, more));
}

#[test]
fn a_module_without_functions_stays() {
    let import = "(import \"host\" \"twice\" (func (param i32) (result i32)))";
    for more in ["", import] {
        let wasm = module([], more);
        assert_eq!(order_functions(&wasm).expect("a valid module"), wasm);
    }
}

#[test]
fn a_module_that_is_not_valid_is_an_error() {
    let wasm = module([steps("f0", [1], 0)], "");
    let cut = &wasm[..wasm.len() - 1];
    assert!(matches!(order_functions(cut), Err(Error::Module(_))));
}

#[test]
fn copies_of_a_function_far_apart_compress_together() {
    let copies = (0..64).map(|place| {
        let constants = numbers(place % 16 + 1).take(400);
        steps(&format!("f{place}"), constants, place)
    });
    let run = "(func (export \"run\") (param i32 i32) (result i64) (i64.extend_i32_s (call $f9 (local.get 0))))";
    let wasm = module(copies, run);
    let compressed = |wasm: &[u8]| miniz_oxide::deflate::compress_to_vec(wasm, 9).len();
    let (before, after) = (compressed(&wasm), compressed(&ordered(&wasm)));
    assert!(after * 2 < before, "{before} -> {after} bytes");
}

#[test]
fn functions_that_share_a_half_follow_each_other() {
    const FUNCTIONS: u32 = 32;
    // Each function shares its second half with the first half of the next one.
    // gzip looks back on two functions.
    let half = |of: u32| numbers(of * 7919 + 1).take(1100);
    let functions = (0..FUNCTIONS).map(|place| {
        let place = place * 13 % FUNCTIONS;
        steps(
            &format!("f{place}"),
            half(place).chain(half(place + 1)),
            place,
        )
    });
    let run = "(func (export \"run\") (param i32 i32) (result i64) (i64.extend_i32_s (call $f9 (local.get 0))))";
    let wasm = module(functions, run);
    let compressed = |wasm: &[u8]| miniz_oxide::deflate::compress_to_vec(wasm, 9).len();
    let (before, after) = (compressed(&wasm), compressed(&ordered(&wasm)));
    assert!(after * 5 < before * 4, "{before} -> {after} bytes");
}

#[test]
fn a_function_keeps_its_names() {
    let functions = (0..12).map(|place| {
        let function = steps(&format!("f{place}"), numbers(place % 3).take(9), place);
        format!("(export \"f{place}\" (func $f{place})) {function}")
    });
    let run =
        "(func $run (export \"run\") (param $a i32) (param $b i32) (result i64) (i64.const 0))";
    let ordered = ordered(&module(functions, run));
    let (mut exports, mut named, mut locals) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    for payload in Parser::new(0).parse_all(&ordered) {
        match payload.expect("a valid module") {
            Payload::ExportSection(section) => {
                exports.extend(section.into_iter().map(|export| {
                    let export = export.expect("an export");
                    (export.index, export.name)
                }));
            }
            Payload::CustomSection(section) => {
                let KnownCustom::Name(names) = section.as_known() else {
                    panic!("{} is no section of names", section.name());
                };
                for part in names {
                    match part.expect("names") {
                        Name::Function(functions) => {
                            named.extend(functions.into_iter().map(|of| {
                                let of = of.expect("a name");
                                (of.index, of.name)
                            }));
                        }
                        Name::Local(functions) => {
                            locals.extend(functions.into_iter().map(|of| {
                                let of = of.expect("the names of a function");
                                (of.index, of.names.count())
                            }));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    assert_eq!(named, exports);
    let of_run = |(&function, &count): (&u32, &u32)| (exports[&function] == "run") == (count == 2);
    assert!(locals.iter().all(of_run), "{locals:?} of {exports:?}");
}
