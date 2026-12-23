//! Moves the branches that a page's first screen does not run out of the
//! wasm functions that it runs.
//!
//! A browser compiles a wasm function whole at its first call, on the thread
//! that draws. The branches that the first screen skips are compiled with the
//! rest and hold up its first frames. [`mark_blocks`] makes a copy of a
//! module that records which code runs. A build opens the page with that copy
//! and reads the marks. [`move_branches`] then gives each branch without a
//! mark a function of its own, which the browser compiles when the branch
//! first runs.

mod blocks;
mod bytes;
mod error;
mod function;
mod live;
mod mark;
mod move_branches;
mod outline;
mod sections;
mod types;

pub use error::Error;
pub use mark::{MARKS_EXPORT, mark_blocks};
pub use move_branches::{Moved, move_branches};
