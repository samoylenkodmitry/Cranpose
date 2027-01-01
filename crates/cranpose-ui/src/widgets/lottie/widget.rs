use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use cranpose_core::{LaunchedEffect, NodeId, remember, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui_graphics::{DrawScope, Size};

use super::{
    error::LottieError,
    model::LottieDocument,
    parse::{decode_bytes, parse_json},
    render::draw_document,
};
use crate::{Modifier, widgets::Canvas};

/// A decoded, immutable Lottie JSON or Telegram `.tgs` vector animation.
///
/// Cheap to clone (`Arc`-backed). Decode once (or memoize with
/// [`rememberLottieComposition`]) and render with [`LottieAnimation`] or
/// [`LottieAnimationAtProgress`].
#[derive(Clone)]
pub struct LottieComposition {
    inner: Arc<LottieCompositionInner>,
}

struct LottieCompositionInner {
    document: LottieDocument,
    hash: u64,
}

impl LottieComposition {
    /// Decodes either UTF-8 Lottie JSON or gzip-compressed `.tgs` bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, LottieError> {
        let document = decode_bytes(bytes)?;
        Ok(Self {
            inner: Arc::new(LottieCompositionInner {
                document,
                hash: fnv1a_64(bytes),
            }),
        })
    }

    /// Decodes a UTF-8 Lottie JSON string.
    pub fn from_json(json: &str) -> Result<Self, LottieError> {
        let document = parse_json(json)?;
        Ok(Self {
            inner: Arc::new(LottieCompositionInner {
                document,
                hash: fnv1a_64(json.as_bytes()),
            }),
        })
    }

    /// Intrinsic canvas width in Lottie units.
    pub fn width(&self) -> f32 {
        self.inner.document.width
    }

    /// Intrinsic canvas height in Lottie units.
    pub fn height(&self) -> f32 {
        self.inner.document.height
    }

    /// Intrinsic canvas dimensions in Lottie units.
    pub fn size(&self) -> Size {
        Size::new(self.width(), self.height())
    }

    /// Nominal frame rate in frames per second.
    pub fn frame_rate(&self) -> f32 {
        self.inner.document.frame_rate
    }

    /// First frame of the animation (`ip`).
    pub fn start_frame(&self) -> f32 {
        self.inner.document.in_point
    }

    /// Exclusive end frame of the animation (`op`).
    pub fn end_frame(&self) -> f32 {
        self.inner.document.out_point
    }

    /// Total duration of one playback iteration in seconds.
    pub fn duration_seconds(&self) -> f32 {
        let frames = (self.end_frame() - self.start_frame()).max(0.0);
        frames / self.frame_rate().max(1e-3)
    }

    /// Draws the composition at normalized progress `progress` in `0.0..=1.0`,
    /// aspect-fitted and centered inside `scope.size()`.
    pub fn draw_at_progress(&self, scope: &mut dyn DrawScope, progress: f32) {
        let p = progress.clamp(0.0, 1.0);
        let span = self.end_frame() - self.start_frame();
        // Clamp slightly inside `end_frame` at p == 1.0 so layers ending at `op` remain visible.
        let frame = self.start_frame() + p * (span - 1e-3).max(0.0);
        self.draw_at_frame(scope, frame);
    }

    /// Draws the composition at an explicit timeline `frame`, aspect-fitted and
    /// centered inside `scope.size()`.
    pub fn draw_at_frame(&self, scope: &mut dyn DrawScope, frame: f32) {
        draw_document(&self.inner.document, frame, scope);
    }
}

impl std::fmt::Debug for LottieComposition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LottieComposition")
            .field("width", &self.width())
            .field("height", &self.height())
            .field("frame_rate", &self.frame_rate())
            .field("start_frame", &self.start_frame())
            .field("end_frame", &self.end_frame())
            .finish()
    }
}

impl PartialEq for LottieComposition {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner) || self.inner.hash == other.inner.hash
    }
}

impl Eq for LottieComposition {}

impl Hash for LottieComposition {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.inner.hash.hash(state);
    }
}

/// How many times [`LottieAnimation`] plays its composition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LottieIterations {
    /// Plays the composition `n` times (`0` holds at the initial frame).
    Finite(u32),
    /// Loops continuously while playing.
    Forever,
}

/// Playback settings for [`LottieAnimation`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LottiePlaybackConfig {
    /// Whether the animation advances on frame ticks.
    pub is_playing: bool,
    /// Number of playback iterations.
    pub iterations: LottieIterations,
    /// Playback speed multiplier (negative plays in reverse).
    pub speed: f32,
    /// Resets progress to the start whenever playback transitions from paused to playing.
    pub restart_on_play: bool,
}

impl Default for LottiePlaybackConfig {
    fn default() -> Self {
        Self {
            is_playing: true,
            iterations: LottieIterations::Forever,
            speed: 1.0,
            restart_on_play: false,
        }
    }
}

impl LottiePlaybackConfig {
    /// Plays the composition once from start to end.
    pub fn once() -> Self {
        Self {
            iterations: LottieIterations::Finite(1),
            ..Self::default()
        }
    }

    /// Sets whether playback is active.
    pub fn with_playing(mut self, is_playing: bool) -> Self {
        self.is_playing = is_playing;
        self
    }

    /// Sets the iteration count.
    pub fn with_iterations(mut self, iterations: LottieIterations) -> Self {
        self.iterations = iterations;
        self
    }

    /// Sets the playback speed multiplier.
    pub fn with_speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }

    /// Sets whether resuming restarts from progress `0.0`.
    pub fn with_restart_on_play(mut self, restart_on_play: bool) -> Self {
        self.restart_on_play = restart_on_play;
        self
    }
}

/// Remembers a decoded [`LottieComposition`] keyed by the payload's length and
/// content hash, avoiding re-decoding on recompositions.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberLottieComposition(bytes: &[u8]) -> Result<LottieComposition, LottieError> {
    let key = (bytes.len(), fnv1a_64(bytes));
    let cache = remember(|| {
        std::cell::RefCell::new(None::<((usize, u64), Result<LottieComposition, LottieError>)>)
    });
    cache.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some((cached_key, cached_result)) = guard.as_ref()
            && *cached_key == key
        {
            return cached_result.clone();
        }
        let decoded = LottieComposition::from_bytes(bytes);
        *guard = Some((key, decoded.clone()));
        decoded
    })
}

/// Plays a decoded [`LottieComposition`] inside a [`Canvas`] driven by
/// Cranpose's frame clock.
#[composable]
pub fn LottieAnimation(
    composition: LottieComposition,
    modifier: Modifier,
    config: LottiePlaybackConfig,
) -> NodeId {
    let progress = rememberMutableStateOf(|| 0.0f32);
    let duration_secs = composition.duration_seconds().max(1e-3);
    let speed_bits = config.speed.to_bits();

    LaunchedEffect(
        (
            composition.clone(),
            config.is_playing,
            config.iterations,
            speed_bits,
            config.restart_on_play,
        ),
        async move |scope| {
            if !config.is_playing || config.speed.abs() < 1e-6 {
                return;
            }
            if matches!(config.iterations, LottieIterations::Finite(0)) {
                return;
            }
            if config.restart_on_play {
                progress.set(if config.speed >= 0.0 { 0.0 } else { 1.0 });
            }
            let clock = scope.runtime().frame_clock();
            let mut last_nanos: Option<u64> = None;
            let mut completed_loops = 0u32;
            loop {
                let now = match config.iterations {
                    LottieIterations::Forever => clock.next_perpetual_frame().await,
                    LottieIterations::Finite(_) => clock.next_frame().await,
                };
                let dt_secs = match last_nanos {
                    Some(prev) => now.saturating_sub(prev) as f32 * 1e-9,
                    None => 0.0,
                };
                last_nanos = Some(now);
                let delta = (dt_secs.min(0.1) * config.speed) / duration_secs;
                let next = progress.get() + delta;
                if let Some((wrapped, done)) =
                    advance_progress(next, config.iterations, &mut completed_loops)
                {
                    progress.set(wrapped);
                    if done {
                        return;
                    }
                }
            }
        },
    );

    Canvas(modifier, move |draw_scope| {
        composition.draw_at_progress(draw_scope, progress.get());
    })
}

/// Draws a [`LottieComposition`] at a fixed normalized `progress` in
/// `0.0..=1.0`, ideal for static first-frame previews or scrubbed timelines.
#[composable]
pub fn LottieAnimationAtProgress(
    composition: LottieComposition,
    progress: f32,
    modifier: Modifier,
) -> NodeId {
    Canvas(modifier, move |draw_scope| {
        composition.draw_at_progress(draw_scope, progress);
    })
}

fn advance_progress(
    next: f32,
    iterations: LottieIterations,
    completed_loops: &mut u32,
) -> Option<(f32, bool)> {
    if (0.0..1.0).contains(&next) {
        return Some((next, false));
    }
    match iterations {
        LottieIterations::Forever => Some((next.rem_euclid(1.0), false)),
        LottieIterations::Finite(limit) => {
            *completed_loops = completed_loops.saturating_add(1);
            if *completed_loops >= limit {
                Some((if next >= 1.0 { 1.0 } else { 0.0 }, true))
            } else {
                Some((next.rem_euclid(1.0), false))
            }
        }
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
