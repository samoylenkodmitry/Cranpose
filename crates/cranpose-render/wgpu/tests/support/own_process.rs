// The modules of a test binary that runs in a process of its own, beside
// the integration tests: the test support and the parts of the crate it
// reads. A binary at the top of `tests/` declares them with
// `own_process_modules!()`.

macro_rules! own_process_modules {
    () => {
        #[path = "../src/record_columns.rs"]
        #[allow(dead_code, reason = "this binary reads a part of the module")]
        mod record_columns;
        #[path = "../src/test_support.rs"]
        #[allow(dead_code, reason = "this binary reads a part of the module")]
        mod shared_test_support;
        #[allow(
            dead_code,
            unused_imports,
            clippy::print_stderr,
            reason = "this binary reads a part of the module, which prints what a test measured"
        )]
        mod support;
    };
}
