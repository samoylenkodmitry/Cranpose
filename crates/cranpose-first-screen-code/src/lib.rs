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
//!
//! [`order_functions`] needs no marks. It puts functions that are alike next
//! to each other, so the module that the browser downloads is smaller.
//!
//! [`request_early`] works on the page's document. The browser asks for the
//! module, and for the programs or the pipelines of the first screen, while it
//! reads the document.

mod alike;
mod blocks;
mod bytes;
mod error;
mod function;
mod live;
mod mark;
mod move_branches;
mod neighbors;
mod order_functions;
mod outline;
mod request_early;
mod sections;
mod types;

pub use error::Error;
pub use mark::{MARKS_EXPORT, mark_blocks};
pub use move_branches::{Moved, move_branches};
pub use order_functions::{order_for_download, order_functions};
pub use request_early::{FileNames, FirstScreenFiles, PageModules, request_early};
