#![expect(
    unsafe_code,
    reason = "runs the renderer in an AAudio stream's callback"
)]

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use cranpose_services::AudioError;

use super::{
    library::{Library, monotonic_nanos},
    stream::{
        Direction, FORMAT_PCM_FLOAT, FORMAT_UNSPECIFIED, Leaked, OutputCallback, RawOutSamples,
        Running, SHARING_MODE_EXCLUSIVE, SHARING_MODE_SHARED, Stream, output_data_callback,
    },
};
use crate::{
    backend::{NOMINAL_CHANNELS, Renderer},
    mixer::RenderStatus,
};

const USAGE_GAME: i32 = 14;
// Pre-allocated render scratch for integer PCM callbacks so the real-time audio thread never
// allocates. Float output streams render directly into AAudio's buffer without using this scratch.
const SCRATCH_SAMPLES: usize = 8_192;

struct DataContext {
    library: &'static Library,
    renderer: Box<dyn Renderer>,
    scratch: Vec<f32>,
}

// A low-latency output stream that runs a renderer. Dropping it closes the stream, then drops
// the renderer on the dropping thread: the stream is declared first, so it drops first.
pub(super) struct OutputStream {
    // `None` after a route change closed the stream and no route took a new one yet.
    stream: Option<Stream>,
    data: Leaked<DataContext>,
    library: &'static Library,
}

impl OutputStream {
    // `connected` turns false when AAudio reports the stream lost.
    pub(super) fn open(
        renderer: Box<dyn Renderer>,
        connected: &Arc<AtomicBool>,
    ) -> Result<Self, AudioError> {
        let library = Library::load()?;
        let data = Leaked::new(DataContext {
            library,
            renderer,
            scratch: vec![0.0; SCRATCH_SAMPLES],
        });
        let stream = open_best_stream(library, &data, connected)?;
        stream.shrink_buffer_to_double_burst();
        Ok(Self {
            stream: Some(stream),
            data,
            library,
        })
    }

    pub(super) fn stream(&self) -> Option<&Stream> {
        self.stream.as_ref()
    }

    // Moves the renderer to a new stream on the current route. AAudio disconnects a stream when
    // the route changes, for example when Bluetooth headphones connect, and a disconnected stream
    // never plays again. The renderer keeps its place, so playback goes on from the same sample.
    pub(super) fn reopen(&mut self, connected: &Arc<AtomicBool>) -> Result<&Stream, AudioError> {
        // Closing joins the old stream's callback thread, so no old callback runs the renderer
        // once the new stream starts. A stream opened while the old one is still open does not
        // get the MMAP path: Android plays it through the AudioTrack mixer of another output.
        self.stream = None;
        connected.store(true, Ordering::Release);
        let stream = open_best_stream(self.library, &self.data, connected).inspect_err(|_| {
            connected.store(false, Ordering::Release);
        })?;
        stream.shrink_buffer_to_double_burst();
        Ok(self.stream.insert(stream))
    }
}

// Raises the buffer size by one burst up to the stream's capacity after a hardware underrun.
pub(super) fn grow_buffer_one_burst(stream: &Stream) -> Option<(i32, i32)> {
    let burst = stream.frames_per_burst();
    let current = stream.buffer_size_in_frames();
    let capacity = stream.buffer_capacity_in_frames();
    if burst <= 0 || current <= 0 || capacity <= 0 || current >= capacity {
        return None;
    }
    let next = current.saturating_add(burst).min(capacity);
    let applied = stream.set_buffer_size_in_frames(next);
    (applied > current).then_some((applied, capacity))
}

// How long from now until the hardware presents the frame that the next render call writes, or
// `None` while the stream has no timestamp.
//
// The thread that owns the stream calls this, so the real-time callback does no extra work.
pub(super) fn output_latency(stream: &Stream) -> Option<Duration> {
    stream.timestamp()?.latency(
        stream.frames_written(),
        monotonic_nanos(),
        stream.sample_rate(),
    )
}

// Request native format + exclusive sharing first so devices with MMAP playback unlock direct
// hardware paths, while AudioFlinger FastMixer devices still return low-latency on the first call.
// Fall back to shared float if the first candidate fails or downgrades out of low-latency mode.
fn open_best_stream(
    library: &'static Library,
    data: &Leaked<DataContext>,
    connected: &Arc<AtomicBool>,
) -> Result<Stream, AudioError> {
    let preferred = Direction::Output {
        usage: USAGE_GAME,
        format: FORMAT_UNSPECIFIED,
        sharing: SHARING_MODE_EXCLUSIVE,
        sample_rate: None,
    };
    let fallback = Direction::Output {
        usage: USAGE_GAME,
        format: FORMAT_PCM_FLOAT,
        sharing: SHARING_MODE_SHARED,
        sample_rate: None,
    };
    match open_raw(library, preferred, data, connected) {
        Ok(stream) if stream.is_low_latency() => Ok(stream),
        Ok(stream) => {
            let preferred_burst = stream.frames_per_burst();
            drop(stream);
            match open_raw(library, fallback, data, connected) {
                Ok(fb) if fb.is_low_latency() => Ok(fb),
                Ok(fb) if preferred_burst <= 0 || fb.frames_per_burst() <= preferred_burst => {
                    Ok(fb)
                }
                Ok(fb) => {
                    drop(fb);
                    open_raw(library, preferred, data, connected)
                }
                Err(_) => open_raw(library, preferred, data, connected),
            }
        }
        Err(first_error) => open_raw(library, fallback, data, connected).map_err(|_| first_error),
    }
}

fn open_raw(
    library: &'static Library,
    direction: Direction,
    data: &Leaked<DataContext>,
    connected: &Arc<AtomicBool>,
) -> Result<Stream, AudioError> {
    // SAFETY: `data` is the `DataContext` that `output_data_callback` reads, and it lives until
    // the stream closes: `OutputStream` declares it after the stream.
    unsafe {
        Stream::open(
            library,
            direction,
            NOMINAL_CHANNELS as i32,
            output_data_callback::<DataContext>,
            data.as_ptr(),
            Arc::clone(connected),
        )
    }
}

fn render_converted<T>(
    context: &mut DataContext,
    dst: &mut [T],
    channels: usize,
    convert: fn(f32) -> T,
) -> bool {
    let chunk_samples = (context.scratch.len() / channels).max(1) * channels;
    let mut keep_going = true;
    for slice in dst.chunks_mut(chunk_samples) {
        let scratch = &mut context.scratch[..slice.len()];
        keep_going = matches!(context.renderer.render(scratch), RenderStatus::Continue);
        for (out, &sample) in slice.iter_mut().zip(scratch.iter()) {
            *out = convert(sample);
        }
    }
    keep_going
}

fn f32_to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
}

fn f32_to_i24_le(sample: f32) -> [u8; 3] {
    let scaled = (f64::from(sample.clamp(-1.0, 1.0)) * 8_388_607.0) as i32;
    let [b0, b1, b2, _] = scaled.to_le_bytes();
    [b0, b1, b2]
}

fn f32_to_i32(sample: f32) -> i32 {
    (f64::from(sample.clamp(-1.0, 1.0)) * f64::from(i32::MAX)) as i32
}

impl OutputCallback for DataContext {
    fn library(&self) -> &'static Library {
        self.library
    }

    fn run_output(
        &mut self,
        _stream: &Running,
        audio: RawOutSamples<'_>,
        sample_rate: i32,
        channels: usize,
    ) -> bool {
        self.renderer
            .set_device_format(sample_rate as f32, channels);
        match audio {
            RawOutSamples::F32(dst) => {
                matches!(self.renderer.render(dst), RenderStatus::Continue)
            }
            RawOutSamples::I16(dst) => render_converted(self, dst, channels, f32_to_i16),
            RawOutSamples::I32(dst) => render_converted(self, dst, channels, f32_to_i32),
            RawOutSamples::I24Packed(bytes) => {
                let (packed, _) = bytes.as_chunks_mut::<3>();
                render_converted(self, packed, channels, f32_to_i24_le)
            }
        }
    }
}
