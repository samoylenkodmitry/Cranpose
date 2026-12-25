//! Platform output devices, and the platform's microphone ([`open_microphone`]).
//!
//! A backend's whole job is to obtain a real-time callback, hand it a
//! [`Renderer`], and keep the stream alive. Everything above the callback is
//! shared, so a new platform is one file.
//!
//! The renderer is a trait rather than the engine's own mixer because the mixer
//! is not the only thing in the workspace that needs a device: `cranpose-media`
//! decodes a track into the same kind of callback. One device per platform,
//! several things to put through it.

use std::{sync::Arc, time::Duration};

use cranpose_services::AudioError;
use parking_lot::Mutex;

use crate::mixer::{Mixer, MixerSeed, RenderStatus};

#[cfg(all(feature = "aaudio", target_os = "android"))]
mod aaudio;

mod microphone;

pub use microphone::{AudioSource, InputFormat, InputPreset, Recorder, open_microphone};

#[cfg(any(
    all(feature = "aaudio", target_os = "android"),
    all(
        feature = "cpal-backend",
        not(any(
            target_os = "android",
            target_os = "ios",
            target_os = "watchos",
            target_arch = "wasm32"
        ))
    )
))]
mod atomic_duration;

#[cfg(any(test, all(feature = "aaudio", target_os = "android")))]
mod hardware_position;

#[cfg(all(feature = "avaudio", any(target_os = "ios", target_os = "watchos")))]
mod avaudio;

#[cfg(all(feature = "avaudio", any(target_os = "ios", target_os = "watchos")))]
mod avaudio_microphone;

#[cfg(all(
    feature = "cpal-backend",
    not(any(
        target_os = "android",
        target_os = "ios",
        target_os = "watchos",
        target_arch = "wasm32"
    ))
))]
mod cpal_device;

#[cfg(all(
    feature = "cpal-backend",
    not(any(
        target_os = "android",
        target_os = "ios",
        target_os = "watchos",
        target_arch = "wasm32"
    ))
))]
mod cpal_microphone;

#[cfg(all(feature = "web-audio", target_arch = "wasm32"))]
mod web_audio;

#[cfg(all(feature = "web-audio", target_arch = "wasm32"))]
mod web_microphone;

#[cfg(all(feature = "web-audio", target_arch = "wasm32"))]
mod page;

#[cfg(all(feature = "web-audio", target_arch = "wasm32"))]
mod render_lead;

/// The rate a renderer is built for before the device reports the one it
/// negotiated. AAudio only tells you after the stream is open, so every
/// renderer starts on an assumption and corrects it in its first callback.
pub const NOMINAL_SAMPLE_RATE: f32 = 48_000.0;

/// The channel count a renderer is built for, and what every backend asks the
/// device for.
pub const NOMINAL_CHANNELS: usize = 2;

/// What a device callback runs.
///
/// Both methods are called on the platform's real-time thread, so neither may
/// allocate, lock or block.
pub trait Renderer: Send {
    /// Reports the format the device actually negotiated. Called before every
    /// render, so it must return immediately when the format has not changed.
    fn set_device_format(&mut self, sample_rate: f32, channels: usize);

    /// Fills `out` with interleaved samples and says whether the device still
    /// has a reason to run.
    fn render(&mut self, out: &mut [f32]) -> RenderStatus;
}

impl Renderer for Mixer {
    fn set_device_format(&mut self, sample_rate: f32, channels: usize) {
        Self::set_device_format(self, sample_rate, channels);
    }

    fn render(&mut self, out: &mut [f32]) -> RenderStatus {
        Self::render(self, out)
    }
}

/// A running output device. Dropping it stops the stream and drops the renderer
/// (and with it everything the renderer still held) on the thread that opened
/// it.
pub trait AudioSink: Send + Sync {
    /// Pauses the stream without discarding it, for an app going away.
    fn suspend(&self) {}
    /// Starts the stream again: after [`suspend`](AudioSink::suspend), and
    /// after the mixer gave the device up for want of anything to play.
    fn resume(&self) {}
    /// Whether the stream is actually running right now.
    ///
    /// NOT a cached flag: ask the platform. `streaming` is set by the engine
    /// and cleared only by the mixer's own data callback, so a stream the
    /// platform reclaims WITHOUT running that callback leaves every liveness
    /// signal the engine owns stuck at "fine" -- and cues are then written into
    /// a dead stream for the life of the process. Observed on a Pixel Watch 3.
    fn is_running(&self) -> bool {
        true
    }

    /// Releases the device after the mixer reported itself idle.
    ///
    /// This is the half of stopping that a real-time callback cannot do for
    /// itself. AAudio's callback returns `Stop`, which on current Android
    /// tears the stream down from the inside; this then makes it explicit, and
    /// is what releases the route on the older releases where returning `Stop`
    /// only ends the callback. cpal has no such return at all, so for that
    /// backend this is the only thing that stops the stream.
    ///
    /// Called from the UI thread, at most once per idle stretch, and only
    /// after the mixer has published that it is no longer streaming.
    fn park(&self) {}

    /// How long a frame takes from the renderer to the output hardware. The time runs from the
    /// render call that writes the frame to the moment that the device presents it. It covers
    /// the buffer of the device and the delay that the device adds. It leaves out
    /// [`render_lead`](AudioSink::render_lead), which the Web Audio backend adds before the render
    /// call. It also leaves out a link beyond the device, such as Bluetooth.
    ///
    /// `None` means that the platform has no value yet or has none at all. AAudio has a value a
    /// moment after the stream starts. The value follows the device while the stream runs, so a
    /// caller that sizes a buffer from it reads it again from time to time. The call does not
    /// wait for the audio thread. AAudio and cpal return the value that the audio thread or the
    /// owner of the stream published last. AVAudioSession and Web Audio read a property of the
    /// platform on the calling thread, so a caller reads them now and then and not on every frame.
    ///
    /// Each backend takes the value from its platform:
    /// - AAudio: `AAudioStream_getTimestamp` with `AAudioStream_getFramesWritten`, read by the
    ///   thread that owns the stream. The estimate can read up to one burst high.
    /// - Core Audio, WASAPI and ALSA, through cpal: the time from the callback to the playback
    ///   of its buffer. Core Audio counts its buffer, its device latency and its safety offset.
    /// - AVAudioSession: `outputLatency` plus `IOBufferDuration`.
    /// - Web Audio: `baseLatency` plus `outputLatency`, which a browser may leave out.
    fn output_latency(&self) -> Option<Duration> {
        None
    }

    /// How long before its sound a render call runs now, on top of the buffer of the device.
    ///
    /// A browser gives a page no real-time callback on the thread that runs the composition, so
    /// the Web Audio backend renders ahead: by 100 ms, and by up to 400 ms while the page has
    /// frames that take longer. A picture that follows a renderer's clock shows the clock this
    /// much earlier than the sound. Every other backend renders on the device's own thread and
    /// returns zero.
    fn render_lead(&self) -> Duration {
        Duration::ZERO
    }

    /// How many frames one render call fills, where the device fixes that number. AAudio reports
    /// `AAudioStream_getFramesPerBurst`. The hosts of cpal report the buffer size of the stream
    /// when it opened. AVAudioSession reports `IOBufferDuration` in frames. Web Audio reports the 1024 frames of
    /// each block. A render call may ask for another number, so a renderer takes its sample count
    /// from the length of its output slice.
    ///
    /// `None` means that the platform gives no number.
    fn frames_per_burst(&self) -> Option<u32> {
        None
    }

    /// How many times the device had no frame to play since the stream opened. Each one is an
    /// audible glitch. A renderer that writes silence because its own queue is empty does not
    /// raise the count, so the count tells an empty queue of the renderer from an empty buffer
    /// of the device. AAudio reports `AAudioStream_getXRunCount`, as the thread that owns the
    /// stream read it a fraction of a second ago. Web Audio counts the frames of the page that
    /// took longer than [`render_lead`](AudioSink::render_lead).
    ///
    /// `None` means that the platform keeps no count.
    fn underrun_count(&self) -> Option<u32> {
        None
    }
}

/// Host-supplied audio output backend for platforms without a built-in OS audio
/// driver (for example bare-metal HD Audio).
pub trait AudioOutputBackend: Send + Sync {
    /// Opens an output stream driving `renderer` and returns its live handle.
    fn open(&self, renderer: Box<dyn Renderer>) -> Result<Box<dyn AudioSink>, AudioError>;
}

/// Host-supplied audio input backend for platforms without a built-in OS
/// microphone driver.
pub trait AudioInputBackend: Send + Sync {
    /// Opens a microphone stream delivering samples to `recorder` and returns
    /// its live handle.
    fn open(
        &self,
        recorder: Box<dyn Recorder>,
        preset: InputPreset,
    ) -> Result<Box<dyn AudioSource>, AudioError>;
}

static PLATFORM_OUTPUT: Mutex<Option<Arc<dyn AudioOutputBackend>>> = Mutex::new(None);
static PLATFORM_INPUT: Mutex<Option<Arc<dyn AudioInputBackend>>> = Mutex::new(None);

/// Installs a custom process-wide audio output backend checked by [`open`] and
/// [`is_compiled`] ahead of compiled OS backends.
pub fn set_platform_output(backend: Arc<dyn AudioOutputBackend>) {
    *PLATFORM_OUTPUT.lock() = Some(backend);
}

/// Removes a custom audio output backend installed via [`set_platform_output`].
pub fn clear_platform_output() {
    *PLATFORM_OUTPUT.lock() = None;
}

/// Installs a custom process-wide audio input backend checked by
/// [`open_microphone`] and [`is_input_compiled`] ahead of compiled OS backends.
pub fn set_platform_input(backend: Arc<dyn AudioInputBackend>) {
    *PLATFORM_INPUT.lock() = Some(backend);
}

/// Removes a custom audio input backend installed via [`set_platform_input`].
pub fn clear_platform_input() {
    *PLATFORM_INPUT.lock() = None;
}

pub(super) fn platform_input() -> Option<Arc<dyn AudioInputBackend>> {
    PLATFORM_INPUT.lock().clone()
}

const fn has_compiled_os_backend() -> bool {
    cfg!(all(feature = "aaudio", target_os = "android"))
        || cfg!(all(
            feature = "avaudio",
            any(target_os = "ios", target_os = "watchos")
        ))
        || cfg!(all(
            feature = "cpal-backend",
            not(any(
                target_os = "android",
                target_os = "ios",
                target_os = "watchos",
                target_arch = "wasm32"
            ))
        ))
        || cfg!(all(feature = "web-audio", target_arch = "wasm32"))
}

/// Whether this build has a real output device compiled in or registered via
/// [`set_platform_output`].
pub fn is_compiled() -> bool {
    PLATFORM_OUTPUT.lock().is_some() || has_compiled_os_backend()
}

/// Whether this build has a real microphone backend compiled in or registered
/// via [`set_platform_input`].
pub fn is_input_compiled() -> bool {
    PLATFORM_INPUT.lock().is_some() || has_compiled_os_backend()
}

/// Opens the platform output device, starts it, and runs `renderer` on it.
///
/// Each arm is a separate `cfg` block, so the explicit returns are what keeps
/// exactly one of them live per target instead of one expression with five
/// conditional parts.
#[allow(
    clippy::needless_return,
    reason = "each cfg arm returns when a platform audio backend is enabled, and falls through otherwise"
)]
pub fn open(renderer: Box<dyn Renderer>) -> Result<Box<dyn AudioSink>, AudioError> {
    if let Some(custom) = PLATFORM_OUTPUT.lock().clone() {
        return custom.open(renderer);
    }
    #[cfg(all(feature = "aaudio", target_os = "android"))]
    {
        return aaudio::open(renderer);
    }

    #[cfg(all(feature = "avaudio", any(target_os = "ios", target_os = "watchos")))]
    {
        return avaudio::open(renderer);
    }

    #[cfg(all(
        feature = "cpal-backend",
        not(any(
            target_os = "android",
            target_os = "ios",
            target_os = "watchos",
            target_arch = "wasm32"
        ))
    ))]
    {
        return cpal_device::open(renderer);
    }

    #[cfg(all(feature = "web-audio", target_arch = "wasm32"))]
    {
        return web_audio::open(renderer);
    }

    #[cfg(not(any(
        all(feature = "aaudio", target_os = "android"),
        all(feature = "avaudio", any(target_os = "ios", target_os = "watchos")),
        all(
            feature = "cpal-backend",
            not(any(
                target_os = "android",
                target_os = "ios",
                target_os = "watchos",
                target_arch = "wasm32"
            ))
        ),
        all(feature = "web-audio", target_arch = "wasm32")
    )))]
    {
        drop(renderer);
        Err(AudioError::Unsupported)
    }
}

pub(crate) fn open_mixer(seed: MixerSeed) -> Result<Box<dyn AudioSink>, AudioError> {
    open(Box::new(Mixer::new(
        seed,
        NOMINAL_SAMPLE_RATE,
        NOMINAL_CHANNELS,
    )))
}

#[cfg(test)]
#[path = "tests/backend_tests.rs"]
mod tests;
