//! Pure-Rust Lottie JSON and gzipped Telegram `.tgs` vector animations.
//!
//! Renders vector compositions directly through Cranpose's [`DrawScope`](crate::DrawScope),
//! working identically across desktop, mobile, web, and bare-metal targets.

mod error;
mod eval;
mod model;
mod parse;
mod render;
mod widget;

pub use error::LottieError;
pub use widget::{
    LottieAnimation, LottieAnimationAtProgress, LottieComposition, LottieIterations,
    LottiePlaybackConfig, rememberLottieComposition,
};

#[cfg(test)]
#[path = "../tests/lottie_tests.rs"]
mod tests;
