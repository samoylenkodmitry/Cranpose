# guard_across_callback

A dylint lint for the AGENTS.md rule that a `RefCell` borrow or a lock lasts a few lines and never spans a callback.

### What it does

The lint finds callbacks that run under a `RefCell` borrow or a lock guard. It checks local bindings and temporary guards in the expression tested by `match`, `if let` or `while let`. The compiler's drop scopes determine whether a temporary survives into a branch. The lint reports these operations:

- a call to a closure, a function pointer or a `dyn Fn`
- a call to a function of the crate whose body reaches a callback, a `dyn` method or the drop of a value that holds a trait object (`Box<dyn Any>`, `Rc<dyn Fn()>`), directly or through other functions, closures and `Drop` impls of the crate
- a `drop` of a value whose drop reaches such code

### Why is this bad?

The callback is code the caller does not see. When it reaches the same cell or lock, the borrow panics or the lock deadlocks, at run time, on the path that happens to re-enter. A `Drop` impl added far away makes an old call re-enter, so the lint follows each call into its body.

### Known problems

The lint skips temporary guards outside scrutinees. It follows calls inside one crate. It treats functions from other crates as plain code. It counts external `dyn` methods only for traits outside the standard library. It misses drops at the end of a scope or inside a standard library function such as `Vec::clear`.

An accessor may lend the guarded data to a closure. The lint skips direct calls such as `f(&*borrow)` or `f(first)` when the pattern binds a reference to the first element. The lint still checks named functions because they can reach the cell through another path.

### Example

```rust
fn notify(listeners: &RefCell<Vec<i32>>, on_change: impl Fn()) {
    let listeners = listeners.borrow();
    on_change();
    drop(listeners);
}
```

Use instead:

```rust
fn notify(listeners: &RefCell<Vec<i32>>, on_change: impl Fn()) {
    let count = listeners.borrow().len();
    on_change();
}
```

### Temporary guards

The borrow in `if let Some(item) = queue.borrow_mut().pop() { notify(item) }` lasts through the call. A separate statement releases the borrow before the test.

```rust
let item = queue.borrow_mut().pop();
if let Some(item) = item {
    notify(item);
}
```

### Running it

`just dylint` installs cargo-dylint and the nightly's compiler components when they are missing, runs the UI test, runs the lint over the workspace and compares its sites with `scripts/ci/dylint_budget.toml`. The lint skips test crates: a test runs its re-entry, so the failure shows, and tests hold a global test lock for their whole body. The library builds with the repo's pinned nightly (`rust-toolchain-nightly.toml`); `rust-toolchain.toml` here names the same date. `cargo +nightly-2026-10-03 test` in this directory runs the UI test in `ui/`.
