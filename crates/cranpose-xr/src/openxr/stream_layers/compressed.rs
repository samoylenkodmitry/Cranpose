//! Queuing, dirty-band accumulation and swapchain draws for `CompressedStreamedScene`.

use std::time::Duration;

use super::android::{EyeTarget, ensure_eye_targets};
use crate::{
    CompressedFrame, CompressedFrames, StreamCounts, StreamedView, StreamedViews,
    foveated_unwarp::FoveatedUnwarp,
    frame_queue::{FrameChoice, FrameQueue},
    openxr::{
        eac_texture::EacTexture,
        external_texture::{ExternalTexture, Pass},
        session::XrSession,
    },
    stream_source::StreamSource,
};

struct ReadyCompressed {
    frame: CompressedFrame,
    views: StreamedViews,
}

pub(super) struct CompressedState {
    queue: FrameQueue<ReadyCompressed>,
    pending_dirty: u64,
    last_size: Option<(u32, u32)>,
    texture: Option<EacTexture>,
    refused: bool,
}

impl Default for CompressedState {
    fn default() -> Self {
        Self {
            queue: FrameQueue::new(),
            pending_dirty: u64::MAX,
            last_size: None,
            texture: None,
            refused: false,
        }
    }
}

pub(super) struct CompressedDraw<'a> {
    pub(super) importer: &'a ExternalTexture,
    pub(super) color_format: u32,
    pub(super) xr_session: &'a XrSession,
    pub(super) eyes: &'a mut [Option<EyeTarget>; 2],
    pub(super) shown_views: &'a mut Option<StreamedViews>,
}

impl CompressedState {
    pub(super) fn counts(&self) -> StreamCounts {
        self.queue.counts()
    }

    pub(super) fn skip(&mut self, frames: &CompressedFrames, source: &StreamSource) {
        while let Some(frame) = frames.next_frame() {
            self.merge_dirty(&frame);
            frames.recycle(frame);
            self.queue.skipped();
        }
        self.drain_queue(frames);
        source.stats.publish(self.queue.counts());
    }

    pub(super) fn update(
        &mut self,
        draw: CompressedDraw<'_>,
        frames: &CompressedFrames,
        source: &StreamSource,
        display_time: Duration,
    ) -> Result<(), String> {
        while let Some(frame) = frames.next_frame() {
            let picture = frame.size();
            match (source.views)(frame.metadata()).checked(picture) {
                Ok(views) => {
                    self.refused = false;
                    let target = views.target_display_time;
                    if let Some(evicted) = self
                        .queue
                        .push_evicting(ReadyCompressed { frame, views }, target)
                    {
                        self.merge_dirty(&evicted.frame);
                        frames.recycle(evicted.frame);
                    }
                }
                Err(reason) => {
                    self.merge_dirty(&frame);
                    frames.recycle(frame);
                    if !self.refused {
                        log::warn!(
                            "cranpose xr: the views of a compressed frame are refused: {reason}"
                        );
                    }
                    self.refused = true;
                    self.queue.skipped();
                }
            }
        }
        let mut skipped_dirty = 0_u64;
        let mut last_size = self.last_size;
        let chosen = self.queue.choose_dropping(display_time, |dropped| {
            skipped_dirty = merge_band_mask(skipped_dirty, &mut last_size, &dropped.frame);
            frames.recycle(dropped.frame);
        });
        self.last_size = last_size;
        self.pending_dirty |= skipped_dirty;

        match chosen {
            FrameChoice::Show(ReadyCompressed { frame, views }) => {
                let draw_result = self.draw(
                    draw.importer,
                    draw.color_format,
                    draw.xr_session,
                    draw.eyes,
                    &frame,
                    &views,
                );
                if draw_result.is_ok() {
                    self.pending_dirty = 0;
                    self.last_size = Some(frame.size());
                    *draw.shown_views = Some(views);
                } else {
                    self.merge_dirty(&frame);
                }
                frames.recycle(frame);
                draw_result
            }
            FrameChoice::PaceRepeat => {
                if let Some(views) = *draw.shown_views {
                    self.redraw(draw.importer, draw.eyes, &views)
                } else {
                    Ok(())
                }
            }
            FrameChoice::Keep => Ok(()),
        }
    }

    pub(super) fn clear_without_importer(&mut self, frames: &CompressedFrames) {
        while let Some(frame) = frames.next_frame() {
            self.merge_dirty(&frame);
            frames.recycle(frame);
            self.queue.skipped();
        }
        self.drain_queue(frames);
    }

    pub(super) fn destroy(&mut self, importer: &ExternalTexture) {
        if let Some(texture) = self.texture.take() {
            texture.destroy(importer);
        }
    }

    fn draw(
        &mut self,
        importer: &ExternalTexture,
        color_format: u32,
        xr_session: &XrSession,
        eyes: &mut [Option<EyeTarget>; 2],
        frame: &CompressedFrame,
        views: &StreamedViews,
    ) -> Result<(), String> {
        let eye_views = [views.left, views.right];
        ensure_eye_targets(importer, color_format, xr_session, eyes, eye_views)?;
        if self.texture.is_none() {
            self.texture = Some(EacTexture::new(importer)?);
        }
        let dirty = if self.last_size == Some(frame.size()) {
            self.pending_dirty | frame.dirty_bands()
        } else {
            u64::MAX
        };
        self.run_eye_passes(eyes, views, |texture, passes| {
            texture.draw(importer, frame, dirty, passes)
        })
    }

    fn redraw(
        &mut self,
        importer: &ExternalTexture,
        eyes: &mut [Option<EyeTarget>; 2],
        views: &StreamedViews,
    ) -> Result<(), String> {
        self.run_eye_passes(eyes, views, |texture, passes| {
            texture.redraw(importer, passes)
        })
    }

    fn run_eye_passes(
        &mut self,
        eyes: &mut [Option<EyeTarget>; 2],
        views: &StreamedViews,
        draw_passes: impl FnOnce(&mut EacTexture, &[Pass<'_>]) -> Result<(), String>,
    ) -> Result<(), String> {
        let Some(texture) = &mut self.texture else {
            return Ok(());
        };
        let [Some(left), Some(right)] = eyes else {
            return Ok(());
        };
        let indices = [left.acquire()?, right.acquire()?];
        let [Some(left_target), Some(right_target)] =
            [left.target_at(indices[0]), right.target_at(indices[1])]
        else {
            return Err("a stream image with no target".into());
        };
        let eye_views = [views.left, views.right];
        let unwarps = eye_views.map(|view| view.foveation.as_ref().map(FoveatedUnwarp::new));
        let pass = |target, eye: &EyeTarget, view: &StreamedView, unwarp| Pass {
            target,
            size: eye.size(),
            part: [view.rect.x, view.rect.y, view.rect.width, view.rect.height],
            unwarp,
            sharpness: view
                .super_resolution
                .and_then(|sr| (sr.sharpness > 0.0).then_some(sr.sharpness)),
        };
        draw_passes(
            texture,
            &[
                pass(left_target, left, &views.left, unwarps[0].as_ref()),
                pass(right_target, right, &views.right, unwarps[1].as_ref()),
            ],
        )?;
        left.release()?;
        right.release()?;
        Ok(())
    }

    fn drain_queue(&mut self, frames: &CompressedFrames) {
        let mut dropped_dirty = self.pending_dirty;
        let mut last_size = self.last_size;
        self.queue.clear_dropping(|dropped| {
            dropped_dirty = merge_band_mask(dropped_dirty, &mut last_size, &dropped.frame);
            frames.recycle(dropped.frame);
        });
        self.pending_dirty = dropped_dirty;
        self.last_size = last_size;
    }

    fn merge_dirty(&mut self, frame: &CompressedFrame) {
        self.pending_dirty = merge_band_mask(self.pending_dirty, &mut self.last_size, frame);
    }
}

fn merge_band_mask(
    current: u64,
    last_size: &mut Option<(u32, u32)>,
    frame: &CompressedFrame,
) -> u64 {
    let size = frame.size();
    match *last_size {
        Some(prev) if prev == size => current | frame.dirty_bands(),
        _ => {
            *last_size = Some(size);
            u64::MAX
        }
    }
}
