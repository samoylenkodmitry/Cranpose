use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};

use cranpose_services::AudioError;
use wasm_bindgen::{JsCast, JsValue, closure::Closure, prelude::wasm_bindgen};
use web_sys::{AudioContext, AudioContextState, AudioScheduledSourceNode};

use crate::backend::{
    AudioSink, NOMINAL_CHANNELS, Renderer,
    page::PAGE,
    render_lead::{RenderLead, START_MARGIN_SECONDS},
};

const BLOCK_FRAMES: usize = 1024;

// A browser starts a context only after the user has acted on the page.
const UNLOCK_EVENTS: [&str; 3] = ["pointerdown", "pointerup", "keydown"];

// An `AudioContext` seen through the two latency properties that web-sys has no binding for. A
// browser that lacks one gives `undefined`, which arrives as NaN.
#[wasm_bindgen]
extern "C" {
    type LatencyContext;

    // `AudioContext.baseLatency` in seconds
    #[wasm_bindgen(method, getter, js_name = baseLatency)]
    fn base_latency(this: &LatencyContext) -> f64;

    // `AudioContext.outputLatency` in seconds
    #[wasm_bindgen(method, getter, js_name = outputLatency)]
    fn output_latency(this: &LatencyContext) -> f64;
}

pub(super) struct Stream {
    context: AudioContext,
    renderer: RefCell<Box<dyn Renderer>>,
    interleaved: RefCell<Vec<f32>>,
    channel: RefCell<Vec<f32>>,
    // Where the last scheduled block ends, once there is one.
    next_start: Cell<Option<f64>>,
    lead: Cell<RenderLead>,
    holes: Cell<u32>,
    wanted: Cell<bool>,
    refill: RefCell<Option<Closure<dyn FnMut()>>>,
    unlock: RefCell<Option<Closure<dyn FnMut()>>>,
}

impl Stream {
    fn refill(&self) {
        if !self.wanted.get() || self.context.state() != AudioContextState::Running {
            return;
        }
        let now = self.context.current_time();
        if let Some(next_start) = self.next_start.get() {
            self.lead
                .set(self.lead.get().after_wait(next_start - now, now));
        }
        while self.scheduled_seconds() < self.lead.get().seconds() {
            if let Err(error) = self.schedule_block() {
                log::warn!("cranpose audio: the browser refused a block: {error:?}");
                return;
            }
        }
    }

    // How much sound the browser still has to play.
    fn scheduled_seconds(&self) -> f64 {
        self.next_start
            .get()
            .map_or(0.0, |next_start| next_start - self.context.current_time())
    }

    fn schedule_block(&self) -> Result<(), JsValue> {
        let sample_rate = self.context.sample_rate();
        let mut interleaved = self.interleaved.borrow_mut();
        let mut renderer = self.renderer.borrow_mut();
        renderer.set_device_format(sample_rate, NOMINAL_CHANNELS);
        let _ = renderer.render(&mut interleaved);

        let buffer = self.context.create_buffer(
            NOMINAL_CHANNELS as u32,
            BLOCK_FRAMES as u32,
            sample_rate,
        )?;
        let mut channel = self.channel.borrow_mut();
        for index in 0..NOMINAL_CHANNELS {
            for (sample, frame) in channel
                .iter_mut()
                .zip(interleaved.as_chunks::<NOMINAL_CHANNELS>().0)
            {
                *sample = frame[index];
            }
            buffer.copy_to_channel(&channel, index as i32)?;
        }

        let source = self.context.create_buffer_source()?;
        source.set_buffer(Some(&buffer));
        source.connect_with_audio_node(&self.context.destination())?;
        if let Some(refill) = self.refill.borrow().as_ref() {
            let scheduled: &AudioScheduledSourceNode = source.as_ref();
            scheduled.set_onended(Some(refill.as_ref().unchecked_ref()));
        }
        // A block the browser gets after its start plays late, over the block
        // that follows it. A hole of silence is the smaller fault. The clock
        // is read here, after the render: the first render of a page is slow.
        let now = self.context.current_time();
        let earliest = now + START_MARGIN_SECONDS;
        let start = match self.next_start.get() {
            Some(next_start) if next_start >= earliest => next_start,
            Some(_) => {
                self.holes.set(self.holes.get() + 1);
                self.lead.set(self.lead.get().after_hole(now));
                earliest
            }
            None => earliest,
        };
        source.start_with_when(start)?;
        self.next_start
            .set(Some(start + BLOCK_FRAMES as f64 / f64::from(sample_rate)));
        Ok(())
    }

    fn run(&self) {
        self.wanted.set(true);
        if self.context.state() == AudioContextState::Running {
            self.refill();
        } else {
            let _ = self.context.resume();
        }
    }

    fn pause(&self) {
        self.wanted.set(false);
        let _ = self.context.suspend();
    }

    fn close(&self) {
        self.wanted.set(false);
        self.context.set_onstatechange(None);
        if let (Some(window), Some(unlock)) = (web_sys::window(), self.unlock.borrow().as_ref()) {
            for event in UNLOCK_EVENTS {
                let _ = window
                    .remove_event_listener_with_callback(event, unlock.as_ref().unchecked_ref());
            }
        }
        let _ = self.context.close();
    }

    // The context's own processing latency plus the latency of the browser's output, the
    // sum that the Web Audio specification gives for the delay from a block's start time to the
    // sound. A browser that reports neither, or only zeros, gives no latency.
    fn output_latency(&self) -> Option<Duration> {
        let context: &LatencyContext = self.context.unchecked_ref();
        let seconds = [context.base_latency(), context.output_latency()]
            .into_iter()
            .filter(|seconds| seconds.is_finite())
            .sum();
        Duration::try_from_secs_f64(seconds)
            .ok()
            .filter(|latency| !latency.is_zero())
    }
}

pub(crate) fn open(renderer: Box<dyn Renderer>) -> Result<Box<dyn AudioSink>, AudioError> {
    let context = AudioContext::new().map_err(|error| {
        AudioError::Backend(format!("the browser gave no audio context: {error:?}"))
    })?;
    let window = web_sys::window()
        .ok_or_else(|| AudioError::Backend("the page has no window to listen on".to_string()))?;

    let stream = Rc::new(Stream {
        context,
        renderer: RefCell::new(renderer),
        interleaved: RefCell::new(vec![0.0; BLOCK_FRAMES * NOMINAL_CHANNELS]),
        channel: RefCell::new(vec![0.0; BLOCK_FRAMES]),
        next_start: Cell::new(None),
        lead: Cell::new(RenderLead::new()),
        holes: Cell::new(0),
        wanted: Cell::new(true),
        refill: RefCell::new(None),
        unlock: RefCell::new(None),
    });

    let refill = callback(&stream, Stream::refill);
    stream
        .context
        .set_onstatechange(Some(refill.as_ref().unchecked_ref()));
    *stream.refill.borrow_mut() = Some(refill);

    let unlock = callback(&stream, |stream| {
        if stream.wanted.get() && stream.context.state() == AudioContextState::Suspended {
            let _ = stream.context.resume();
        }
    });
    for event in UNLOCK_EVENTS {
        window
            .add_event_listener_with_callback(event, unlock.as_ref().unchecked_ref())
            .map_err(|error| {
                AudioError::Backend(format!("the page refused an input listener: {error:?}"))
            })?;
    }
    *stream.unlock.borrow_mut() = Some(unlock);

    stream.run();
    log::debug!(
        "cranpose audio: Web Audio stream at {} Hz",
        stream.context.sample_rate()
    );

    let slot = PAGE.with(|page| page.streams.insert(stream));
    Ok(Box::new(WebAudioSink { slot }))
}

fn callback(stream: &Rc<Stream>, run: fn(&Stream)) -> Closure<dyn FnMut()> {
    let stream: Weak<Stream> = Rc::downgrade(stream);
    Closure::new(move || {
        if let Some(stream) = stream.upgrade() {
            run(&stream);
        }
    })
}

// The stream holds values of the page, which stay on the thread that made
// them. The sink names its stream, so the sink itself can cross threads as
// the `AudioSink` contract asks.
struct WebAudioSink {
    slot: usize,
}

impl WebAudioSink {
    fn stream(&self) -> Option<Rc<Stream>> {
        PAGE.with(|page| page.streams.get(self.slot))
    }

    fn with_stream(&self, run: impl FnOnce(&Stream)) {
        if let Some(stream) = self.stream() {
            run(&stream);
        }
    }
}

impl AudioSink for WebAudioSink {
    fn suspend(&self) {
        self.with_stream(Stream::pause);
    }

    fn resume(&self) {
        self.with_stream(Stream::run);
    }

    fn park(&self) {
        self.with_stream(Stream::pause);
    }

    fn output_latency(&self) -> Option<Duration> {
        self.stream()?.output_latency()
    }

    fn render_lead(&self) -> Duration {
        self.stream().map_or(Duration::ZERO, |stream| {
            Duration::from_secs_f64(stream.lead.get().seconds())
        })
    }

    fn frames_per_burst(&self) -> Option<u32> {
        Some(BLOCK_FRAMES as u32)
    }

    fn underrun_count(&self) -> Option<u32> {
        Some(self.stream()?.holes.get())
    }
}

impl Drop for WebAudioSink {
    fn drop(&mut self) {
        let stream = PAGE.with(|page| page.streams.take(self.slot));
        if let Some(stream) = stream {
            stream.close();
        }
    }
}
