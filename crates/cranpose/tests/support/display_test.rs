// The libtest protocol of a test binary without a harness, whose one test
// needs a display that a recipe provides: the test runs only when ignored
// tests are asked for.

#[expect(
    clippy::print_stdout,
    reason = "cargo test and nextest read libtest list and result lines"
)]
pub(crate) fn run(name: &str, test: impl FnOnce()) {
    let mut list = false;
    let mut ignored = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--bench" => return,
            "--list" => list = true,
            "--ignored" | "--include-ignored" => ignored = true,
            _ => {}
        }
    }
    if list {
        if ignored {
            println!("{name}: test");
        }
        return;
    }
    if ignored {
        test();
        println!("test {name} ... ok");
    }
}
