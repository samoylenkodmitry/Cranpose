//! GIF89a and GIF87a playback from an immutable encoded file.
use std::{io::Cursor, num::NonZeroU64, sync::Arc, time::Duration};

use cranpose_core::{LaunchedEffect, State, delay, mutableStateOf, rememberKeyed};
use cranpose_macros::composable;
use cranpose_ui_graphics::ImageBitmap;
use gif::{ColorOutput, DecodeOptions, Decoder, DisposalMethod, Frame, MemoryLimit};

use super::{ImageCacheLimits, ImageLoadError, ImageLoadState, on_decode_thread};
use crate::monotonic_nanos;

/// Playback policy for a GIF held in memory.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GifPlayback {
    /// Show the first frame without starting an animation.
    Still,
    /// Keep the final frame after the first pass.
    Once,
    /// Repeat an animation until it leaves the composition.
    Loop,
}

#[derive(Clone)]
struct Source(Arc<[u8]>);

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Decodes GIF frames on the shared image workers and presents each at its encoded time.
/// Keep the byte allocation stable across recompositions. Changing the bytes or the
/// playback policy starts a new sequence. Leaving composition cancels further decoding.
/// A single-frame image stops after its first frame even in loop mode.
#[composable]
pub fn rememberGifImage(bytes: Arc<[u8]>, playback: GifPlayback) -> State<ImageLoadState> {
    let identity = (Source(Arc::clone(&bytes)), playback);
    let state = rememberKeyed(identity.clone(), |_| {
        mutableStateOf(ImageLoadState::Loading)
    });
    LaunchedEffect(identity, async move |scope| {
        let mut stream = Stream {
            bytes,
            playback,
            pass: None,
        };
        let mut next_at = None;
        loop {
            let result = on_decode_thread(move || stream.advance()).await;
            let picture = match result {
                Ok(Some((next, picture))) => {
                    stream = next;
                    picture
                }
                Ok(None) => return,
                Err(error) => {
                    state.set(ImageLoadState::Failed(error));
                    return;
                }
            };
            if let Some(deadline) = next_at {
                let now = monotonic_nanos();
                if deadline > now {
                    delay(Duration::from_nanos(deadline - now)).await;
                } else {
                    // Files with no delay must still yield to the display clock.
                    scope.with_frame_nanos(|_| ()).await;
                }
            }
            state.set(ImageLoadState::Ready(picture.bitmap));
            if playback == GifPlayback::Still {
                return;
            }
            next_at = Some(monotonic_nanos().saturating_add(picture.nanos));
        }
    });
    state.as_state()
}

struct Stream {
    bytes: Arc<[u8]>,
    playback: GifPlayback,
    pass: Option<Pass>,
}

struct Picture {
    bitmap: ImageBitmap,
    nanos: u64,
}

impl Stream {
    fn advance(mut self) -> Result<Option<(Self, Picture)>, ImageLoadError> {
        if self.pass.is_none() {
            self.pass = Some(Pass::open(&self.bytes)?);
        }
        let Some(pass) = &mut self.pass else {
            return Ok(None);
        };
        if let Some(picture) = pass.read()? {
            return Ok(Some((self, picture)));
        }
        if pass.frames == 0 {
            return Err(ImageLoadError::Decode("GIF contains no frames".into()));
        }
        if pass.frames == 1 || self.playback != GifPlayback::Loop {
            return Ok(None);
        }
        *pass = Pass::open(&self.bytes)?;
        let first = pass.read()?;
        Ok(first.map(|picture| (self, picture)))
    }
}

struct Pass {
    reader: Decoder<Cursor<Arc<[u8]>>>,
    canvas: Vec<u8>,
    frames: usize,
}

impl Pass {
    fn open(bytes: &Arc<[u8]>) -> Result<Self, ImageLoadError> {
        // Bound the canvas, decoder output, displayed bitmap and next bitmap together.
        let limit = ImageCacheLimits::default().memory_bytes / 4;
        let mut options = DecodeOptions::new();
        options.set_color_output(ColorOutput::RGBA);
        options.check_frame_consistency(true);
        if let Some(size) = NonZeroU64::new(limit as u64) {
            options.set_memory_limit(MemoryLimit::Bytes(size));
        }
        let reader = options
            .read_info(Cursor::new(Arc::clone(bytes)))
            .map_err(invalid)?;
        let size = usize::from(reader.width())
            .checked_mul(usize::from(reader.height()))
            .and_then(|pixels| pixels.checked_mul(4))
            .filter(|size| *size > 0 && *size <= limit)
            .ok_or_else(|| ImageLoadError::Decode("GIF canvas outside the image budget".into()))?;
        Ok(Self {
            reader,
            canvas: vec![0; size],
            frames: 0,
        })
    }

    fn read(&mut self) -> Result<Option<Picture>, ImageLoadError> {
        let width = self.reader.width();
        let height = self.reader.height();
        let Some(frame) = self.reader.read_next_frame().map_err(invalid)? else {
            return Ok(None);
        };
        let pixels = compose(&mut self.canvas, usize::from(width) * 4, frame)?;
        let bitmap =
            ImageBitmap::from_rgba8(width.into(), height.into(), pixels).map_err(invalid)?;
        self.frames += 1;
        // GIF graphic-control delays count hundredths of a second.
        Ok(Some(Picture {
            bitmap,
            nanos: u64::from(frame.delay) * 10_000_000,
        }))
    }
}

fn invalid(error: impl std::fmt::Display) -> ImageLoadError {
    ImageLoadError::Decode(error.to_string())
}

// Each frame can describe just a rectangle. Retain the canvas after disposal,
// including the unchanged pixels behind a transparent part of the patch.
fn compose(canvas: &mut [u8], stride: usize, frame: &Frame<'_>) -> Result<Vec<u8>, ImageLoadError> {
    let left = usize::from(frame.left) * 4;
    let top = usize::from(frame.top);
    let row = usize::from(frame.width) * 4;
    let height = usize::from(frame.height);
    if row == 0
        || height == 0
        || left + row > stride
        || top + height > canvas.len() / stride
        || frame.buffer.len() != row * height
    {
        return Err(ImageLoadError::Decode("Invalid GIF frame bounds".into()));
    }
    let mut shown = canvas.to_vec();
    for (y, patch) in frame.buffer.chunks_exact(row).enumerate() {
        let begin = (top + y) * stride + left;
        let range = begin..begin + row;
        let output = &mut shown[range.clone()];
        for (pixel, rgba) in output
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(patch.as_chunks::<4>().0)
        {
            if rgba[3] != 0 {
                *pixel = *rgba;
            }
        }
        match frame.dispose {
            DisposalMethod::Previous => {}
            DisposalMethod::Background => canvas[range].fill(0),
            DisposalMethod::Any | DisposalMethod::Keep => canvas[range].copy_from_slice(output),
        }
    }
    Ok(shown)
}
