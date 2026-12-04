use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use cranpose_services::AudioError;

use super::{
    output_stream::{OutputStream, grow_buffer_one_burst, output_latency},
    stream::{Stream, StreamState},
};
use crate::backend::{AudioSink, Renderer, atomic_duration::AtomicDuration};

// How often the owner thread reads the stream's latency and underrun count while the stream
// runs. This crate keeps AAudio's timestamp call out of the real-time callback, so the callback
// does no extra work. A reader on a frame loop does not wait for AAudio either. The owner thread
// makes the calls, and the sink returns the last values. The latency changes over seconds. A
// quarter of a second gives the first value soon after the hardware reports its first timestamp.
const READING_INTERVAL: Duration = Duration::from_millis(250);

// What the owner thread read from the stream last.
struct Readings {
    output_latency: AtomicDuration,
    underruns: AtomicU32,
    // Zero while the stream reports no burst. The burst does not change while a stream is open,
    // but a new route needs a new stream, which can have another burst.
    frames_per_burst: AtomicU32,
}

impl Readings {
    fn read(&self, stream: &Stream) -> u32 {
        if let Some(latency) = output_latency(stream) {
            self.output_latency.store(latency);
        }
        let underruns = u32::try_from(stream.xrun_count()).unwrap_or(0);
        self.underruns.store(underruns, Ordering::Relaxed);
        underruns
    }

    fn read_burst(&self, stream: &Stream) {
        let frames = u32::try_from(stream.frames_per_burst()).unwrap_or(0);
        self.frames_per_burst.store(frames, Ordering::Relaxed);
    }
}

pub(crate) fn open(renderer: Box<dyn Renderer>) -> Result<Box<dyn AudioSink>, AudioError> {
    let connected = Arc::new(AtomicBool::new(true));
    let readings = Arc::new(Readings {
        output_latency: AtomicDuration::new(),
        underruns: AtomicU32::new(0),
        frames_per_burst: AtomicU32::new(0),
    });
    let (requests, request_rx) = mpsc::channel();
    let (startup_tx, startup_rx) = mpsc::sync_channel(1);
    let worker_connected = Arc::clone(&connected);
    let worker_readings = Arc::clone(&readings);
    let worker = thread::Builder::new()
        .name("cranpose-aaudio".into())
        .spawn(move || {
            run_worker(
                renderer,
                worker_connected,
                worker_readings,
                request_rx,
                startup_tx,
            );
        })
        .map_err(|error| {
            AudioError::Backend(format!("failed to start the AAudio owner thread: {error}"))
        })?;

    match startup_rx.recv() {
        Ok(Ok(())) => Ok(Box::new(AAudioSink {
            requests: Some(requests),
            connected,
            readings,
            worker: Some(worker),
        })),
        Ok(Err(error)) => {
            join_worker(worker);
            Err(error)
        }
        Err(_) => {
            join_worker(worker);
            Err(AudioError::Backend(
                "AAudio owner thread stopped during startup".into(),
            ))
        }
    }
}

fn run_worker(
    renderer: Box<dyn Renderer>,
    connected: Arc<AtomicBool>,
    readings: Arc<Readings>,
    requests: mpsc::Receiver<StreamRequest>,
    startup: mpsc::SyncSender<Result<(), AudioError>>,
) {
    let output = match open_stream(renderer, &connected) {
        Ok(output) => output,
        Err(error) => {
            connected.store(false, Ordering::Release);
            let _ = startup.send(Err(error));
            return;
        }
    };
    let Some(stream) = output
        .stream()
        .filter(|stream| stream_is_usable(stream, &connected))
    else {
        let _ = startup.send(Err(AudioError::Backend(
            "AAudio stream disconnected during startup".into(),
        )));
        return;
    };
    readings.read_burst(stream);
    if startup.send(Ok(())).is_err() {
        stop_stream(stream);
        return;
    }

    let last_underruns = readings.read(stream);
    Owner {
        output,
        connected,
        readings,
        playing: true,
        reconnect_failed: false,
        last_underruns,
    }
    .run(&requests);
}

// The stream and what the owner thread knows about it between wakes.
struct Owner {
    output: OutputStream,
    connected: Arc<AtomicBool>,
    readings: Arc<Readings>,
    // Whether the owner of the sink wants sound: a started stream plays until a suspend or a
    // park.
    playing: bool,
    // Whether the last attempt to replace a disconnected stream failed, so a route that takes
    // no stream for a while logs one warning rather than one per wake.
    reconnect_failed: bool,
    last_underruns: u32,
}

impl Owner {
    fn run(mut self, requests: &mpsc::Receiver<StreamRequest>) {
        loop {
            match wait_for_request(requests, self.output.stream(), self.playing) {
                Wake::Request(request) => self.serve(request),
                Wake::Interval => self.check(),
                Wake::Closed => break,
            }
        }
        self.connected.store(false, Ordering::Release);
        if let Some(stream) = self.output.stream() {
            stop_stream(stream);
        }
    }

    fn serve(&mut self, request: StreamRequest) {
        let operation = request.operation;
        match operation {
            StreamOperation::Resume => self.playing = true,
            StreamOperation::Suspend | StreamOperation::Park => self.playing = false,
            StreamOperation::IsRunning => {}
        }
        let stream = self.follow_route().then(|| self.output.stream()).flatten();
        let Some(stream) = stream else {
            let _ = request.completed.send(false);
            return;
        };
        let available = apply_operation(stream, operation, &self.connected);
        let _ = request.completed.send(available);
        let underruns = self.readings.read(stream);
        if matches!(operation, StreamOperation::Resume) {
            self.last_underruns = underruns;
        }
    }

    fn check(&mut self) {
        let stream = self.follow_route().then(|| self.output.stream()).flatten();
        let Some(stream) = stream else {
            return;
        };
        let underruns = self.readings.read(stream);
        if underruns <= self.last_underruns {
            return;
        }
        self.last_underruns = underruns;
        if let Some((size, capacity)) = grow_buffer_one_burst(stream) {
            log::info!(
                "cranpose audio: AAudio output underrun ({underruns}), raised buffer to {size}/{capacity} frames"
            );
        }
    }

    // Replaces a stream that AAudio disconnected. Returns whether the sink has a usable stream;
    // the thread tries again at its next wake when no route takes a new stream yet.
    fn follow_route(&mut self) -> bool {
        if self.connected.load(Ordering::Acquire) && self.output.stream().is_some() {
            return true;
        }
        match reconnect(&mut self.output, &self.connected, self.playing) {
            Ok(stream) => {
                self.reconnect_failed = false;
                self.readings.read_burst(stream);
                self.last_underruns = self.readings.read(stream);
                true
            }
            Err(error) => {
                if !self.reconnect_failed {
                    log::warn!(
                        "cranpose audio: the AAudio output could not move to the new route: {error}"
                    );
                }
                self.reconnect_failed = true;
                false
            }
        }
    }
}

enum Wake {
    Request(StreamRequest),
    Interval,
    Closed,
}

// Waits for the next request. While the owner wants sound, the thread wakes at an interval to
// read the stream and to replace a stream that a route change disconnected. A stream that does
// not run has nothing new to read, so the thread sleeps until a request comes.
fn wait_for_request(
    requests: &mpsc::Receiver<StreamRequest>,
    stream: Option<&Stream>,
    playing: bool,
) -> Wake {
    let running = stream.is_some_and(|stream| {
        let state = stream.state();
        state == StreamState::STARTING || state == StreamState::STARTED
    });
    if !playing && !running {
        return requests.recv().map_or(Wake::Closed, Wake::Request);
    }
    match requests.recv_timeout(READING_INTERVAL) {
        Ok(request) => Wake::Request(request),
        Err(mpsc::RecvTimeoutError::Timeout) => Wake::Interval,
        Err(mpsc::RecvTimeoutError::Disconnected) => Wake::Closed,
    }
}

// Replaces a stream that AAudio disconnected, and starts the new one when the owner wants sound.
fn reconnect<'a>(
    output: &'a mut OutputStream,
    connected: &Arc<AtomicBool>,
    playing: bool,
) -> Result<&'a Stream, AudioError> {
    let stream = output.reopen(connected)?;
    if playing {
        stream
            .request_start()
            .map_err(|failure| failure.in_context("failed to start the AAudio output stream"))?;
    }
    log::info!(
        "cranpose audio: AAudio output moved to a new route at {} Hz, perf {}, sharing {}, burst {}",
        stream.sample_rate(),
        stream.performance_mode_name(),
        stream.sharing_mode_name(),
        stream.frames_per_burst(),
    );
    Ok(stream)
}

fn open_stream(
    renderer: Box<dyn Renderer>,
    connected: &Arc<AtomicBool>,
) -> Result<OutputStream, AudioError> {
    let output = OutputStream::open(renderer, connected)?;
    if let Some(stream) = output.stream() {
        stream
            .request_start()
            .map_err(|failure| failure.in_context("failed to start the AAudio output stream"))?;
        log::info!(
            "cranpose audio: AAudio output at {} Hz, {} channels, format {}, perf {}, sharing {}, burst {}, buffer {}/{} frames",
            stream.sample_rate(),
            stream.channel_count(),
            stream.format_name(),
            stream.performance_mode_name(),
            stream.sharing_mode_name(),
            stream.frames_per_burst(),
            stream.buffer_size_in_frames(),
            stream.buffer_capacity_in_frames(),
        );
    }
    Ok(output)
}

#[derive(Clone, Copy)]
enum StreamOperation {
    Suspend,
    Resume,
    IsRunning,
    Park,
}

struct StreamRequest {
    operation: StreamOperation,
    completed: mpsc::SyncSender<bool>,
}

struct AAudioSink {
    requests: Option<mpsc::Sender<StreamRequest>>,
    connected: Arc<AtomicBool>,
    readings: Arc<Readings>,
    worker: Option<JoinHandle<()>>,
}

impl AAudioSink {
    fn request(&self, operation: StreamOperation) -> bool {
        let Some(requests) = self.requests.as_ref() else {
            return false;
        };
        let (completed, result) = mpsc::sync_channel(1);
        if requests
            .send(StreamRequest {
                operation,
                completed,
            })
            .is_err()
        {
            self.connected.store(false, Ordering::Release);
            return false;
        }
        result.recv().unwrap_or_else(|_| {
            self.connected.store(false, Ordering::Release);
            false
        })
    }
}

impl AudioSink for AAudioSink {
    fn suspend(&self) {
        self.request(StreamOperation::Suspend);
    }

    fn resume(&self) {
        self.request(StreamOperation::Resume);
    }

    // A disconnected stream is replaced on the owner thread before it answers, so this reports
    // false only when no route takes a new stream.
    fn is_running(&self) -> bool {
        self.request(StreamOperation::IsRunning)
    }

    fn park(&self) {
        self.request(StreamOperation::Park);
    }

    fn output_latency(&self) -> Option<Duration> {
        self.readings.output_latency.load()
    }

    fn frames_per_burst(&self) -> Option<u32> {
        Some(self.readings.frames_per_burst.load(Ordering::Relaxed)).filter(|&frames| frames > 0)
    }

    fn underrun_count(&self) -> Option<u32> {
        Some(self.readings.underruns.load(Ordering::Relaxed))
    }
}

impl Drop for AAudioSink {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(worker) = self.worker.take() {
            join_worker(worker);
        }
    }
}

fn apply_operation(stream: &Stream, operation: StreamOperation, connected: &AtomicBool) -> bool {
    match operation {
        StreamOperation::Suspend => {
            if let Err(error) = stream.request_pause() {
                log::warn!("failed to pause the AAudio stream: {error}");
            }
        }
        StreamOperation::Resume => {
            if stream.state() == StreamState::STARTED
                && let Err(error) = stream.request_stop()
            {
                log::warn!("failed to settle the AAudio stream before starting it: {error}");
            }
            if let Err(error) = stream.request_start() {
                log::warn!("failed to restart the AAudio stream: {error}");
            }
        }
        StreamOperation::IsRunning => {}
        StreamOperation::Park => {
            if let Err(error) = stream.request_stop() {
                log::warn!("failed to release the idle AAudio stream: {error}");
            }
        }
    }
    stream_is_usable(stream, connected)
}

fn stream_is_usable(stream: &Stream, connected: &AtomicBool) -> bool {
    let usable = connected.load(Ordering::Acquire)
        && !matches!(
            stream.state(),
            StreamState::UNINITIALIZED
                | StreamState::CLOSING
                | StreamState::CLOSED
                | StreamState::DISCONNECTED
        );
    if !usable {
        connected.store(false, Ordering::Release);
    }
    usable
}

fn stop_stream(stream: &Stream) {
    if let Err(error) = stream.request_stop() {
        log::warn!("failed to stop the AAudio stream: {error}");
    }
}

fn join_worker(worker: JoinHandle<()>) {
    if worker.join().is_err() {
        log::error!("AAudio owner thread panicked");
    }
}
