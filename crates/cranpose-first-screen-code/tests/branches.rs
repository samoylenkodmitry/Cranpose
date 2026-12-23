// One module for every way in which a branch enters, runs and leaves.

mod common;

use common::moved;

// More code than the least that is worth a move, mixing `$x`.
fn filler() -> String {
    "(local.set $x (i32.add (i32.mul (local.get $x) (i32.const 1103515245)) (i32.const 123456789)))\n".repeat(6)
}

// Runs `body`, with FILL standing for code that is worth a move, recorded
// where the first argument is 0. Returns how many branches moved.
fn branches(body: &str) -> usize {
    let text = format!(
        "(module (memory (export \"memory\") 1) (type $step (func (param i32) (result i32)))
           (table funcref (elem $double))
           (func $double (param i32) (result i32) (i32.shl (local.get 0) (i32.const 1)))
           (func (export \"run\") (param $a i32) (param $b i32) (result i64) (local $x i32) (local $y i64) (local $z f64)
             (local.set $x (i32.const 7)) (local.set $y (i64.const 9)) (local.set $z (f64.const 2.5))
             {}
             (i64.add (i64.xor (local.get $y) (i64.extend_i32_u (local.get $x))) (i64.trunc_sat_f64_s (local.get $z)))))",
        body.replace("FILL", &filler())
    );
    moved(
        &wat::parse_str(&text).expect("the module's text"),
        &[(0, 0)],
    )
    .branches
}

#[test]
fn a_branch_that_runs_on_reads_and_writes_locals() {
    let count = branches(
        "(if (local.get $a) (then FILL (local.set $y (i64.extend_i32_s (local.get $x))) (local.set $z (f64.add (local.get $z) (f64.const 1)))))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_local_written_on_one_way_through_a_branch_keeps_its_value_on_the_other() {
    let count = branches(
        "(if (local.get $a) (then FILL (if (local.get $b) (then (local.set $y (i64.const 1))))
           (if (i32.eq (local.get $a) (i32.const 2)) (then (local.set $z (f64.const 8))) (else (local.set $y (i64.const 3))))))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_local_written_in_one_arm_keeps_its_value_in_the_other() {
    let count = branches(
        "(if (local.get $a) (then FILL
           (if (local.get $b) (then (local.set $y (i64.const 1))) (else (local.set $z (f64.convert_i64_s (local.get $y)))))))
         (local.set $y (i64.const 5))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_local_read_only_where_a_later_jump_lands_comes_back() {
    let count = branches(
        "(block $out (if (local.get $a) (then FILL (local.set $y (i64.const 4))))
           (br_if $out (local.get $b)) (local.set $y (i64.const 6)))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_local_read_only_in_the_next_round_of_a_loop_comes_back() {
    let count = branches(
        "(loop $again (local.set $z (f64.add (local.get $z) (f64.convert_i64_s (local.get $y))))
           (if (local.get $a) (then FILL (local.set $y (i64.const 4))))
           (local.set $b (i32.shr_u (local.get $b) (i32.const 1))) (br_if $again (local.get $b)))
         (local.set $y (i64.const 6))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_gives_results_to_the_code_after_it() {
    let count = branches(
        "(if (result i32 i64) (local.get $a)
           (then FILL (local.get $x) (i64.const 40)) (else (i32.const 1) (i64.const 2)))
         (local.set $y) (local.set $x)",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_takes_the_operands_that_wait_on_the_stack() {
    let count = branches(
        "(local.set $x (block $out (result i32)
           (i32.add (local.get $b) (br_if $out (i32.const 5) (i32.eqz (local.get $a)))) FILL (i32.add (local.get $x))))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_with_one_way_out_jumps() {
    let count = branches(
        "(block $out (block $in (br_if $in (i32.eqz (local.get $a))) FILL (local.set $y (i64.const 4)) (br $out))
           (local.set $z (f64.const 12)))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_with_two_ways_out() {
    let count = branches(
        "(block $out (if (local.get $a) (then FILL (br_if $out (local.get $b)) (local.set $y (i64.const 4))))
           (local.set $z (f64.const 12)))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_with_two_ways_out_that_never_runs_on() {
    let count = branches(
        "(block $far (block $near (if (local.get $a) (then FILL (br_if $far (local.get $b)) (br $near)))
             (local.set $z (f64.const 12))) (local.set $y (i64.const 5)))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_with_many_ways_out() {
    let ways = |last: &str| {
        format!(
            "(block $c (block $b2 (block $a2 (if (local.get $a)
               (then FILL (block $on (br_table $a2 $b2 $c $on (local.get $a))) {last}))
               (local.set $z (f64.const 12))) (local.set $y (i64.const 5))) (local.set $x (i32.const 77)))"
        )
    };
    assert_eq!(
        branches(&ways("(local.set $y (i64.const 6))")),
        1,
        "one way runs on"
    );
    assert_eq!(branches(&ways("(br $c)")), 1, "no way runs on");
}

#[test]
fn a_branch_leaves_with_values_of_its_own_for_every_way_out() {
    let count = branches(
        "(local.set $y (block $far (result i64) (local.set $x (block $near (result i32)
             (if (result i32) (local.get $a)
               (then FILL FILL (drop (br_if $far (i64.const 21) (i32.eq (local.get $a) (i32.const 2))))
                 (drop (br_if $near (i32.const 22) (local.get $b))) (local.get $x))
               (else (i32.const 3))))) (local.get $y)))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_returns_from_the_function() {
    let count =
        branches("(if (local.get $a) (then FILL (return (i64.extend_i32_u (local.get $x)))))");
    assert_eq!(count, 1);
}

#[test]
fn a_branch_returns_or_runs_on() {
    let count = branches(
        "(if (local.get $a) (then FILL (if (local.get $b) (then (return (i64.const 31)))) (local.set $y (i64.const 6))))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_ends_in_a_trap() {
    let count = branches(
        "(if (i32.gt_s (local.get $a) (i32.const 3)) (then FILL (i32.store (i32.const 8) (local.get $x)) (unreachable)))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_in_a_loop_goes_round_again_or_leaves_it() {
    let count = branches(
        "(local.set $b (i32.const 5)) (block $out (loop $again
           (local.set $b (i32.sub (local.get $b) (i32.const 1)))
           (if (local.get $a) (then FILL (br_if $out (i32.eq (local.get $a) (local.get $b)))
             (local.set $y (i64.add (local.get $y) (i64.extend_i32_s (local.get $x)))) (br_if $again (local.get $b))))
           (br_if $again (local.get $b))))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_holds_a_loop_and_nested_blocks() {
    let count = branches(
        "(if (local.get $a) (then (local.set $b (i32.const 4)) (loop $again FILL (block $skip
             (br_if $skip (i32.and (local.get $b) (i32.const 1)))
             (block $in (br_table $in $skip (local.get $a))) (local.set $y (i64.extend_i32_s (local.get $x))))
           (local.set $b (i32.sub (local.get $b) (i32.const 1))) (br_if $again (local.get $b)))))",
    );
    assert_eq!(count, 1);
}

#[test]
fn a_branch_calls_functions_and_writes_memory() {
    let count = branches(
        "(if (local.get $a) (then FILL (i32.store (i32.const 4) (call $double (local.get $x)))
           (local.set $x (call_indirect (type $step) (i32.load (i32.const 4)) (i32.const 0)))))",
    );
    assert_eq!(count, 1);
}

#[test]
fn an_else_branch_and_the_code_after_a_jump_move_on_their_own() {
    let count = branches(
        "(if (i32.eqz (local.get $a)) (then (local.set $y (i64.const 2))) (else FILL))
         (block $out (br_if $out (i32.eqz (local.get $b))) FILL (local.set $z (f64.const 3)))",
    );
    assert_eq!(count, 2);
}

#[test]
fn a_short_branch_and_a_branch_that_ran_stay() {
    assert_eq!(
        branches("(if (local.get $a) (then (local.set $x (i32.const 5))))"),
        0
    );
    assert_eq!(branches("(if (i32.eqz (local.get $a)) (then FILL))"), 0);
}
