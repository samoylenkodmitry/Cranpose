//! Zero-copy `XR_KHR_android_surface_swapchain` direct projection streams.
//!
//! Decoders write directly into OpenXR Android surface swapchains with no `AImageReader`,
//! `EGLImage`, or GLES copy pass. Decoded frame reports keep each eye's pose and field of view
//! synchronized with the picture on the surface.

use std::rc::Rc;

use cranpose::{DecodedFrames, ExternalSurface};
use openxr as xr;

use crate::{
    StreamCounts, StreamedView, StreamedViews,
    openxr::{
        graphics::Api,
        session::{Alpha, ProjectionEye, ProjectionLayer, RowOrigin, XrSession},
        surface_swapchain,
    },
    stream_source::{StreamFrames, StreamSource},
};

// An Android surface swapchain paired with its native window handle.
struct DirectSurface {
    // Declared before `swapchain` so the native window handle releases before `xrDestroySwapchain`.
    _surface: ExternalSurface,
    swapchain: xr::Swapchain<Api>,
    size: (u32, u32),
}

// Zero-copy direct surface swapchain(s) for `DirectStreamedScene` or `DirectStereoStreamedScene`.
enum DirectTarget {
    Combined(DirectSurface),
    Stereo([DirectSurface; 2]),
}

// Per-stream state for direct surface projection.
#[derive(Default)]
pub(super) struct DirectState {
    target: Option<DirectTarget>,
    counts: StreamCounts,
    refused: bool,
}

impl DirectState {
    pub(super) fn is_active(&self) -> bool {
        self.target.is_some()
    }

    pub(super) fn counts(&self) -> StreamCounts {
        self.counts
    }

    pub(super) fn skip(&mut self, source: &StreamSource) {
        match &source.frames {
            StreamFrames::Direct {
                frames: Some(frames),
                ..
            } => {
                while frames.next_report().is_some() {
                    self.counts.skipped += 1;
                }
            }
            StreamFrames::DirectStereo {
                frames: Some([left, right]),
                ..
            } => {
                while left.next_report().is_some() {
                    self.counts.skipped += 1;
                }
                while right.next_report().is_some() {}
            }
            _ => {}
        }
        source.stats.publish(self.counts);
    }

    pub(super) fn update(
        &mut self,
        xr_session: &XrSession,
        source: &StreamSource,
        views: &mut Option<StreamedViews>,
    ) -> Result<(), String> {
        match &source.frames {
            StreamFrames::Direct {
                size,
                on_surface,
                frames,
            } => {
                self.ensure_combined(xr_session, *size, on_surface)?;
                if let Some(frames) = frames {
                    self.drain_reports(frames, None, *size, *size, source, views);
                }
            }
            StreamFrames::DirectStereo {
                eye_size,
                on_surfaces,
                frames,
            } => {
                self.ensure_stereo(xr_session, *eye_size, on_surfaces)?;
                if let Some([left, right]) = frames {
                    self.drain_reports(left, Some(right), *eye_size, *eye_size, source, views);
                }
            }
            StreamFrames::Combined(_) | StreamFrames::Stereo(_) | StreamFrames::Compressed(_) => {}
        }
        Ok(())
    }

    pub(super) fn layer<'a>(&'a self, views: &StreamedViews) -> Option<ProjectionLayer<'a>> {
        let target = self.target.as_ref()?;
        let eye = |surface: &'a DirectSurface, view: &StreamedView| ProjectionEye {
            swapchain: &surface.swapchain,
            size: surface.size,
            rect: Some(view.rect),
            pose: view.pose,
            fov: view.fov,
            depth: None,
            space_warp: None,
        };
        let eyes = match target {
            DirectTarget::Combined(surface) => {
                [eye(surface, &views.left), eye(surface, &views.right)]
            }
            DirectTarget::Stereo([left, right]) => {
                [eye(left, &views.left), eye(right, &views.right)]
            }
        };
        Some(ProjectionLayer {
            alpha: Alpha::Ignored,
            origin: RowOrigin::TopDown,
            eyes,
            sharpening: views.sharpening,
        })
    }

    fn ensure_combined(
        &mut self,
        xr_session: &XrSession,
        size: (u32, u32),
        on_surface: &Rc<dyn Fn(ExternalSurface)>,
    ) -> Result<(), String> {
        if let Some(DirectTarget::Combined(existing)) = &mut self.target {
            if existing.size == size {
                return Ok(());
            }
            if surface_swapchain::update_dimensions(&xr_session.session, &existing.swapchain, size)?
            {
                existing.size = size;
                return Ok(());
            }
        }
        let (swapchain, surface) = surface_swapchain::create(&xr_session.session, size)?;
        on_surface(surface.clone());
        self.target = Some(DirectTarget::Combined(DirectSurface {
            _surface: surface,
            swapchain,
            size,
        }));
        Ok(())
    }

    fn ensure_stereo(
        &mut self,
        xr_session: &XrSession,
        eye_size: (u32, u32),
        on_surfaces: &Rc<dyn Fn([ExternalSurface; 2])>,
    ) -> Result<(), String> {
        if let Some(DirectTarget::Stereo([left, right])) = &mut self.target {
            if left.size == eye_size && right.size == eye_size {
                return Ok(());
            }
            let ok_l = surface_swapchain::update_dimensions(
                &xr_session.session,
                &left.swapchain,
                eye_size,
            )?;
            let ok_r = surface_swapchain::update_dimensions(
                &xr_session.session,
                &right.swapchain,
                eye_size,
            )?;
            if ok_l && ok_r {
                left.size = eye_size;
                right.size = eye_size;
                return Ok(());
            }
        }
        let (left_sc, left_surf) = surface_swapchain::create(&xr_session.session, eye_size)?;
        let (right_sc, right_surf) = surface_swapchain::create(&xr_session.session, eye_size)?;
        on_surfaces([left_surf.clone(), right_surf.clone()]);
        self.target = Some(DirectTarget::Stereo([
            DirectSurface {
                _surface: left_surf,
                swapchain: left_sc,
                size: eye_size,
            },
            DirectSurface {
                _surface: right_surf,
                swapchain: right_sc,
                size: eye_size,
            },
        ]));
        Ok(())
    }

    fn drain_reports(
        &mut self,
        primary: &DecodedFrames,
        secondary: Option<&DecodedFrames>,
        left_size: (u32, u32),
        right_size: (u32, u32),
        source: &StreamSource,
        out_views: &mut Option<StreamedViews>,
    ) {
        let mut latest = None;
        let mut count = 0u64;
        while let Some(info) = primary.next_report() {
            latest = Some(info.metadata);
            count += 1;
        }
        if let Some(other) = secondary {
            while let Some(info) = other.next_report() {
                latest = Some(info.metadata);
            }
        }
        let Some(metadata) = latest else {
            if out_views.is_some() {
                self.counts.repeated += 1;
            }
            return;
        };
        self.counts.skipped += count.saturating_sub(1);
        let checked = if secondary.is_some() {
            (source.views)(metadata).checked_stereo(left_size, right_size)
        } else {
            (source.views)(metadata).checked(left_size)
        };
        match checked {
            Ok(views) => {
                self.refused = false;
                *out_views = Some(views);
                self.counts.shown += 1;
            }
            Err(reason) => {
                if !self.refused {
                    log::warn!(
                        "cranpose xr: the views of a direct streamed frame are refused: {reason}"
                    );
                }
                self.refused = true;
                self.counts.skipped += 1;
            }
        }
    }
}
