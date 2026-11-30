#![expect(
    unsafe_code,
    reason = "runs the recorder in an AAudio stream's callback"
)]

use std::{
    ops::Deref,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
};

use cranpose_services::AudioError;

use super::{
    library::{Library, monotonic_nanos},
    stream::{
        Direction, FORMAT_PCM_FLOAT, FORMAT_PCM_I16, FORMAT_UNSPECIFIED, InputCallback, Leaked,
        RawSamples, Running, SHARING_MODE_EXCLUSIVE, SHARING_MODE_SHARED, Stream,
        input_data_callback,
    },
};
use crate::backend::{
    atomic_duration::AtomicDuration,
    hardware_position::HardwarePosition,
    microphone::{InputFormat, InputPreset, Recorder, captured_at},
};

const INPUT_PRESET_GENERIC: i32 = 1;
const INPUT_PRESET_VOICE_RECOGNITION: i32 = 6;
const INPUT_PRESET_VOICE_COMMUNICATION: i32 = 7;
const INPUT_PRESET_VOICE_PERFORMANCE: i32 = 10;
// Most Android low-latency capture HALs run natively at 48 kHz; requesting it avoids AudioFlinger
// resampling when supported.
const PREFERRED_SAMPLE_RATE: i32 = 48_000;
// Pre-allocated conversion buffer for PCM_I16 callbacks so the real-time audio thread never
// allocates.
const SCRATCH_SAMPLES: usize = 8_192;
// A voice is one channel. The device mixes several microphones down to it.
const CHANNELS: i32 = 1;
// The oldest age of a buffer that a capture time can have
const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(1);
// The word of a capture time that the owner thread has not published.
const UNKNOWN: i64 = i64::MIN;

// What the owner thread and the callback tell each other about the stream's timing.
pub(super) struct Timing {
    // The capture time on `CLOCK_MONOTONIC` of the stream's frame 0, from the stream's last
    // timestamp. The callback finds the time of its buffer from the stream's count of frames read.
    frame_zero_nanos: AtomicI64,
    // How old the first frame of the last record call was.
    pub(super) age: AtomicDuration,
}

impl Timing {
    pub(super) fn new() -> Self {
        Self {
            frame_zero_nanos: AtomicI64::new(UNKNOWN),
            age: AtomicDuration::new(),
        }
    }

    fn frame_zero(&self) -> Option<HardwarePosition> {
        match self.frame_zero_nanos.load(Ordering::Relaxed) {
            UNKNOWN => None,
            nano_time => Some(HardwarePosition {
                frame_position: 0,
                nano_time,
            }),
        }
    }
}

struct DataContext {
    library: &'static Library,
    recorder: Box<dyn Recorder>,
    timing: Arc<Timing>,
    scratch: Vec<f32>,
}

// An open input stream (16-bit PCM or 32-bit float) that runs a recorder. Dropping it closes the
// stream, then drops the recorder on the dropping thread: the stream is declared first, so it
// drops first.
pub(super) struct InputStream {
    stream: Stream,
    _data: Leaked<DataContext>,
}

impl Deref for InputStream {
    type Target = Stream;

    fn deref(&self) -> &Stream {
        &self.stream
    }
}

impl InputStream {
    // `connected` turns false when AAudio reports the stream lost.
    pub(super) fn open(
        recorder: Box<dyn Recorder>,
        preset: InputPreset,
        timing: Arc<Timing>,
        connected: Arc<AtomicBool>,
    ) -> Result<Self, AudioError> {
        let library = Library::load()?;
        let data = Leaked::new(DataContext {
            library,
            recorder,
            timing,
            scratch: vec![0.0; SCRATCH_SAMPLES],
        });
        let (primary_preset, fallback_preset) = preset_codes(preset);
        let stream = open_best_stream(library, primary_preset, fallback_preset, &data, &connected)?;
        shrink_input_buffer(&stream);
        Ok(Self {
            stream,
            _data: data,
        })
    }

    // Reads the stream's timestamp and publishes the capture time of its frame 0. The thread that
    // owns the stream calls this, so the real-time callback does no extra work. Returns whether a
    // time was published.
    pub(super) fn publish_timing(&self, timing: &Timing) -> bool {
        let frame_zero = self
            .timestamp()
            .and_then(|position| position.time_of(0, self.sample_rate()))
            .and_then(|nanos| i64::try_from(nanos).ok())
            .filter(|&nanos| nanos != UNKNOWN);
        if let Some(nanos) = frame_zero {
            timing.frame_zero_nanos.store(nanos, Ordering::Relaxed);
        }
        frame_zero.is_some()
    }
}

fn preset_codes(preset: InputPreset) -> (i32, i32) {
    let primary = match preset {
        InputPreset::VoiceRecognition => INPUT_PRESET_VOICE_RECOGNITION,
        InputPreset::VoiceCommunication => INPUT_PRESET_VOICE_COMMUNICATION,
        InputPreset::VoicePerformance => INPUT_PRESET_VOICE_PERFORMANCE,
        InputPreset::Generic => INPUT_PRESET_GENERIC,
    };
    let fallback = if primary == INPUT_PRESET_VOICE_PERFORMANCE {
        INPUT_PRESET_VOICE_RECOGNITION
    } else {
        primary
    };
    (primary, fallback)
}

// Probe a small set of native/16-bit configurations until AAudio actually grants
// PERFORMANCE_MODE_LOW_LATENCY (MMAP_NOIRQ or FastCapture). AAudio silently downgrades mismatched
// formats to PERFORMANCE_MODE_NONE while still returning Ok, so a downgraded stream is closed
// before trying the next candidate to free maxOpenCount=1 HAL ports. Keeping the list short avoids
// stalling AudioFlinger's capture thread on devices where low latency is unavailable for a preset.
fn open_best_stream(
    library: &'static Library,
    primary_preset: i32,
    fallback_preset: i32,
    data: &Leaked<DataContext>,
    connected: &Arc<AtomicBool>,
) -> Result<Stream, AudioError> {
    let mut fallback: Option<(i32, Direction)> = None;
    let mut last_error = None;
    let candidates = low_latency_candidates(primary_preset);
    let last_index = candidates.len() - 1;
    for (index, direction) in candidates.into_iter().enumerate() {
        match open_raw(library, direction, data, connected) {
            Ok(stream) if stream.is_low_latency() => return Ok(stream),
            Ok(stream) => {
                let burst = stream.frames_per_burst();
                if index == last_index && !has_smaller_burst(fallback, burst) {
                    return Ok(stream);
                }
                record_fallback(&mut fallback, burst, direction);
                drop(stream);
            }
            Err(error) => last_error = Some(error),
        }
    }
    open_fallback(
        library,
        fallback.map(|(_, dir)| dir),
        fallback_preset,
        data,
        connected,
        last_error,
    )
}

fn burst_key(burst: i32) -> i32 {
    if burst > 0 { burst } else { i32::MAX }
}

fn has_smaller_burst(fallback: Option<(i32, Direction)>, burst: i32) -> bool {
    fallback.is_some_and(|(best, _)| best < burst_key(burst))
}

fn record_fallback(fallback: &mut Option<(i32, Direction)>, burst: i32, direction: Direction) {
    let key = burst_key(burst);
    if fallback.is_none_or(|(best, _)| key < best) {
        *fallback = Some((key, direction));
    }
}

fn shrink_input_buffer(stream: &Stream) {
    let burst = stream.frames_per_burst();
    let capacity = stream.buffer_capacity_in_frames();
    if burst > 0 && capacity > 0 {
        let target = burst.saturating_mul(2).min(capacity);
        let _ = stream.set_buffer_size_in_frames(target);
    }
}

fn low_latency_candidates(preset: i32) -> [Direction; 3] {
    let dir = |format, sharing, sample_rate| Direction::Input {
        preset,
        format,
        sharing,
        sample_rate,
    };
    [
        dir(
            FORMAT_UNSPECIFIED,
            SHARING_MODE_EXCLUSIVE,
            Some(PREFERRED_SAMPLE_RATE),
        ),
        dir(
            FORMAT_PCM_I16,
            SHARING_MODE_EXCLUSIVE,
            Some(PREFERRED_SAMPLE_RATE),
        ),
        dir(FORMAT_UNSPECIFIED, SHARING_MODE_SHARED, None),
    ]
}

fn open_raw(
    library: &'static Library,
    direction: Direction,
    data: &Leaked<DataContext>,
    connected: &Arc<AtomicBool>,
) -> Result<Stream, AudioError> {
    // SAFETY: `data` is the `DataContext` that `input_data_callback` reads, and it lives until the
    // stream closes: `InputStream` declares it after the stream.
    unsafe {
        Stream::open(
            library,
            direction,
            CHANNELS,
            input_data_callback::<DataContext>,
            data.as_ptr(),
            Arc::clone(connected),
        )
    }
}

fn open_fallback(
    library: &'static Library,
    best: Option<Direction>,
    fallback_preset: i32,
    data: &Leaked<DataContext>,
    connected: &Arc<AtomicBool>,
    last_error: Option<AudioError>,
) -> Result<Stream, AudioError> {
    if let Some(direction) = best
        && let Ok(stream) = open_raw(library, direction, data, connected)
    {
        return Ok(stream);
    }
    let universal = Direction::Input {
        preset: fallback_preset,
        format: FORMAT_PCM_FLOAT,
        sharing: SHARING_MODE_SHARED,
        sample_rate: None,
    };
    open_raw(library, universal, data, connected).map_err(|error| last_error.unwrap_or(error))
}

#[derive(Clone, Copy)]
struct InputChunk {
    first: i64,
    now: i64,
    sample_rate: i32,
    channels: usize,
}

fn deliver_samples(
    recorder: &mut dyn Recorder,
    timing: &Timing,
    chunk: InputChunk,
    samples: &[f32],
) {
    let format = InputFormat {
        sample_rate: chunk.sample_rate as f32,
        channels: chunk.channels,
    };
    // A platform whose timestamp counts from another start gives an age of seconds, which
    // says nothing: such a buffer has no capture time.
    let age = timing
        .frame_zero()
        .and_then(|zero| zero.age(chunk.first, chunk.now, chunk.sample_rate))
        .filter(|age| *age < MAX_AGE);
    if let Some(age) = age {
        timing.age.store(age);
    }
    recorder.record(samples, format, age.and_then(captured_at));
}

fn deliver_converted<T: Copy>(
    context: &mut DataContext,
    samples: &[T],
    mut chunk: InputChunk,
    convert: fn(T) -> f32,
) {
    let chunk_samples = (context.scratch.len() / chunk.channels).max(1) * chunk.channels;
    for slice in samples.chunks(chunk_samples) {
        for (dst, &src) in context.scratch[..slice.len()].iter_mut().zip(slice) {
            *dst = convert(src);
        }
        deliver_samples(
            &mut *context.recorder,
            &context.timing,
            chunk,
            &context.scratch[..slice.len()],
        );
        chunk.first += (slice.len() / chunk.channels) as i64;
    }
}

impl InputCallback for DataContext {
    fn library(&self) -> &'static Library {
        self.library
    }

    fn run_input(
        &mut self,
        stream: &Running,
        audio: RawSamples<'_>,
        sample_rate: i32,
        channels: usize,
    ) -> bool {
        let total_samples = match audio {
            RawSamples::I16(samples) => samples.len(),
            RawSamples::I24Packed(bytes) => bytes.len() / 3,
            RawSamples::I32(samples) => samples.len(),
            RawSamples::F32(samples) => samples.len(),
        };
        // The stream's number of this buffer's first frame, in AAudio's count of frames read: the
        // count of the timestamp's position.
        let chunk = InputChunk {
            first: (stream.frames_read() - (total_samples / channels) as i64).max(0),
            now: monotonic_nanos(),
            sample_rate,
            channels,
        };
        match audio {
            RawSamples::F32(samples) => {
                deliver_samples(&mut *self.recorder, &self.timing, chunk, samples);
            }
            RawSamples::I16(samples) => {
                deliver_converted(self, samples, chunk, |s| f32::from(s) * (1.0 / 32_768.0));
            }
            RawSamples::I32(samples) => {
                deliver_converted(self, samples, chunk, |s| s as f32 * (1.0 / 2_147_483_648.0));
            }
            RawSamples::I24Packed(bytes) => {
                let (packed, _) = bytes.as_chunks::<3>();
                deliver_converted(self, packed, chunk, |[b0, b1, b2]| {
                    i32::from_le_bytes([0, b0, b1, b2]) as f32 * (1.0 / 2_147_483_648.0)
                });
            }
        }
        true
    }
}
