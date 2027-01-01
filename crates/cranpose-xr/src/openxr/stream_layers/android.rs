//! The streamed scenes: a projection layer for each, from the frames of a decoder.
//!
//! A frame holds both eyes' pictures (or one eye per decoder in stereo mode). Decoded
//! `AHardwareBuffer` frames wait in a small queue, draw into eye swapchains (with optional
//! foveated unwarping, SGSR, and `XR_FB_space_warp` motion-vector generation), and submit with
//! the exact render pose and field of view. Direct surface scenes decode straight into
//! `XR_KHR_android_surface_swapchain`s with zero GPU copy pass.

use std::{rc::Rc, time::Duration};

use cranpose::{CropRect, VideoFrame};
use openxr as xr;

use super::{
    compressed::{CompressedDraw, CompressedState},
    direct::DirectState,
};
use crate::{
    SpaceWarp, StreamedView, StreamedViews,
    foveated_unwarp::FoveatedUnwarp,
    frame_queue::{FrameChoice, FrameQueue},
    openxr::{
        external_texture::{ExternalTexture, Pass, Target},
        graphics::{Api, Graphics},
        session::{Alpha, EyeSpaceWarp, ProjectionEye, ProjectionLayer, RowOrigin, XrSession},
        space_warp_pass::{
            DEPTH_FORMATS, MOTION_VECTOR_FORMAT, MotionPass, MotionTarget, SpaceWarpPass,
        },
        stream_costs::Costs,
    },
    space::Space,
    space_warp::{
        REFERENCE_PLANE_DEPTH, gl_depth_for_distance, ndc_z_scale, reprojection_homography,
    },
    stereo_pair::{EyeSide, StereoPair},
    stream_source::{StreamFrames, StreamSource},
};

// One eye's color swapchain for hardware-buffer and compressed EAC streams.
pub(super) struct EyeTarget {
    swapchain: xr::Swapchain<Api>,
    size: (u32, u32),
    targets: Vec<Target>,
    shown: bool,
}

// One eye's quarter-resolution motion-vector (`GL_RGBA16F`) and depth swapchains for SpaceWarp.
struct SpaceWarpEye {
    motion: xr::Swapchain<Api>,
    depth: xr::Swapchain<Api>,
    size: (u32, u32),
    depth_count: usize,
    // Flat `motion_count * depth_count` FBOs indexed by `motion_idx * depth_count + depth_idx`.
    targets: Vec<MotionTarget>,
    shown: bool,
}

// One decoded picture for both eyes, or one decoded picture per eye.
enum ReadyFrames {
    Combined(VideoFrame),
    Stereo([VideoFrame; 2]),
}

// A decoded frame with the views that the app gave it, which the compositor accepts.
struct Ready {
    frames: ReadyFrames,
    views: StreamedViews,
}

// A streamed scene as the backend keeps it.
struct Stream {
    id: u64,
    queue: FrameQueue<Ready>,
    pair: StereoPair<VideoFrame>,
    held: Option<ReadyFrames>,
    eyes: [Option<EyeTarget>; 2],
    space_warp_eyes: [Option<SpaceWarpEye>; 2],
    space_warp_params: Option<SpaceWarp>,
    compressed: CompressedState,
    direct: DirectState,
    views: Option<StreamedViews>,
    failed: bool,
    refused: bool,
}

struct DrawFormats {
    color: u32,
    depth: Option<u32>,
}

pub(crate) struct StreamLayers {
    importer: Option<ExternalTexture>,
    space_warp_pass: SpaceWarpPass,
    formats: DrawFormats,
    streams: Vec<Stream>,
    costs: Costs,
}

impl StreamLayers {
    pub(crate) fn new(graphics: &Graphics, xr_session: &XrSession) -> Self {
        let mut costs = None;
        let importer = match ExternalTexture::new(graphics) {
            Ok(mut importer) => {
                costs = Some(Costs::new(&mut importer));
                Some(importer)
            }
            Err(error) => {
                log::warn!("cranpose xr: no streamed scenes: {error}");
                None
            }
        };
        let offered = xr_session
            .session
            .enumerate_swapchain_formats()
            .unwrap_or_default();
        let [srgb, linear] = Graphics::FORMATS.map(|format| format.api);
        let color = if offered.contains(&srgb) {
            srgb
        } else {
            linear
        };
        let depth = DEPTH_FORMATS
            .into_iter()
            .find(|format| offered.contains(format));
        Self {
            importer,
            space_warp_pass: SpaceWarpPass::default(),
            formats: DrawFormats { color, depth },
            streams: Vec::new(),
            costs: costs.unwrap_or_default(),
        }
    }

    // Drops the frames of each scene while the runtime shows no app layers.
    pub(crate) fn skip(&mut self, space: &Space) {
        let sources = space.streams();
        self.sync(&sources);
        for (id, source) in sources {
            if let Some(stream) = self.streams.iter_mut().find(|stream| stream.id == id) {
                stream.skip_source(&source);
            }
        }
    }

    // Updates every streamed scene for `display_time`.
    pub(crate) fn update(&mut self, xr_session: &XrSession, space: &Space, display_time: Duration) {
        let sources = space.streams();
        self.sync(&sources);
        for (id, source) in sources {
            let Some(stream) = self.streams.iter_mut().find(|stream| stream.id == id) else {
                continue;
            };
            if matches!(
                source.frames,
                StreamFrames::Direct { .. } | StreamFrames::DirectStereo { .. }
            ) {
                if !stream.failed
                    && let Err(error) = stream.direct.update(xr_session, &source, &mut stream.views)
                {
                    log::error!("cranpose xr: the direct streamed scene {id} ends: {error}");
                    stream.failed = true;
                }
                source.stats.publish(stream.direct.counts());
                continue;
            }
            if let StreamFrames::Compressed(frames) = &source.frames {
                if let (Some(importer), false) = (self.importer.as_mut(), stream.failed) {
                    let draw = CompressedDraw {
                        importer,
                        color_format: self.formats.color,
                        xr_session,
                        eyes: &mut stream.eyes,
                        shown_views: &mut stream.views,
                    };
                    if let Err(error) =
                        stream
                            .compressed
                            .update(draw, frames, &source, display_time)
                    {
                        log::error!(
                            "cranpose xr: the compressed streamed scene {id} ends: {error}"
                        );
                        stream.failed = true;
                    }
                } else {
                    stream.compressed.clear_without_importer(frames);
                }
                source.stats.publish(stream.compressed.counts());
                continue;
            }
            stream.intake(&source);
            if let (Some(importer), false) = (self.importer.as_mut(), stream.failed) {
                match stream.queue.choose(display_time) {
                    FrameChoice::Show(ready) => {
                        self.costs.begin(importer);
                        let drawn = draw_frame(
                            importer,
                            &mut self.space_warp_pass,
                            &self.formats,
                            xr_session,
                            stream,
                            ready,
                        );
                        self.costs.end(importer);
                        if let Err(error) = drawn {
                            log::error!("cranpose xr: the streamed scene {id} ends: {error}");
                            stream.failed = true;
                        }
                    }
                    FrameChoice::PaceRepeat => {
                        if let Some(params) = &mut stream.space_warp_params {
                            params.skip_frame = true;
                        }
                        self.costs.begin(importer);
                        let drawn = redraw_held(importer, stream);
                        self.costs.end(importer);
                        if let Err(error) = drawn {
                            log::error!("cranpose xr: the streamed scene {id} ends: {error}");
                            stream.failed = true;
                        }
                    }
                    FrameChoice::Keep => {
                        if let Some(params) = &mut stream.space_warp_params {
                            // No new frame arrived this tick: mark frame-skip so the compositor
                            // does not extrapolate a repeated picture with stale motion vectors.
                            params.skip_frame = true;
                        }
                    }
                }
            } else {
                stream.queue.clear();
            }
            source.stats.publish(stream.queue.counts());
        }
    }

    fn sync(&mut self, sources: &[(u64, Rc<StreamSource>)]) {
        if let Some(importer) = &self.importer {
            for stream in self
                .streams
                .iter_mut()
                .filter(|stream| !sources.iter().any(|(id, _)| *id == stream.id))
            {
                delete_targets(importer, stream);
            }
        }
        self.streams
            .retain(|stream| sources.iter().any(|(id, _)| *id == stream.id));
        for (id, _) in sources {
            if !self.streams.iter().any(|stream| stream.id == *id) {
                self.streams.push(Stream {
                    id: *id,
                    queue: FrameQueue::new(),
                    pair: StereoPair::default(),
                    held: None,
                    eyes: [None, None],
                    space_warp_eyes: [None, None],
                    space_warp_params: None,
                    compressed: CompressedState::default(),
                    direct: DirectState::default(),
                    views: None,
                    failed: false,
                    refused: false,
                });
            }
        }
    }

    // The layers of the scenes that have shown a frame.
    pub(crate) fn sync_layer_budget(&mut self, space: &Space) -> usize {
        let sources = space.streams();
        self.sync(&sources);
        self.streams.iter().filter(|stream| !stream.failed).count()
    }

    pub(crate) fn has_active(&self) -> bool {
        self.streams.iter().any(|stream| !stream.failed)
    }

    pub(crate) fn layers(&self) -> impl Iterator<Item = ProjectionLayer<'_>> + use<'_> {
        self.streams
            .iter()
            .filter(|stream| !stream.failed)
            .filter_map(Stream::layer)
    }
}

impl Drop for StreamLayers {
    fn drop(&mut self) {
        let Some(importer) = &self.importer else {
            return;
        };
        for stream in &mut self.streams {
            delete_targets(importer, stream);
        }
        self.space_warp_pass.destroy(importer);
    }
}

fn delete_targets(importer: &ExternalTexture, stream: &mut Stream) {
    stream.compressed.destroy(importer);
    for eye in stream.eyes.iter_mut().filter_map(Option::take) {
        for target in eye.targets {
            importer.delete_target(target);
        }
    }
    for eye in stream.space_warp_eyes.iter_mut().filter_map(Option::take) {
        for target in eye.targets {
            SpaceWarpPass::delete_target(importer, target);
        }
    }
}

impl Stream {
    fn layer(&self) -> Option<ProjectionLayer<'_>> {
        let views = self.views?;
        if self.direct.is_active() {
            return self.direct.layer(&views);
        }
        let [Some(left), Some(right)] = &self.eyes else {
            return None;
        };
        let sw = match (self.space_warp_params, &self.space_warp_eyes) {
            (Some(params), [Some(sw_l), Some(sw_r)]) if sw_l.shown && sw_r.shown => {
                [Some((sw_l, params)), Some((sw_r, params))]
            }
            _ => [None, None],
        };
        (left.shown && right.shown).then(|| ProjectionLayer {
            alpha: Alpha::Ignored,
            origin: RowOrigin::BottomUp,
            eyes: [
                projection_eye(left, &views.left, sw[0]),
                projection_eye(right, &views.right, sw[1]),
            ],
            sharpening: views.sharpening,
        })
    }

    fn skip_source(&mut self, source: &StreamSource) {
        match &source.frames {
            StreamFrames::Combined(frames) => {
                while frames.next_frame().is_some() {
                    self.queue.skipped();
                }
            }
            StreamFrames::Stereo([left, right]) => {
                for frames in [left, right] {
                    while frames.next_frame().is_some() {
                        self.queue.skipped();
                    }
                }
                for _ in 0..self.pair.clear() {
                    self.queue.skipped();
                }
            }
            StreamFrames::Compressed(frames) => {
                self.compressed.skip(frames, source);
                return;
            }
            StreamFrames::Direct { .. } | StreamFrames::DirectStereo { .. } => {
                self.direct.skip(source);
                return;
            }
        }
        self.queue.clear();
        source.stats.publish(self.queue.counts());
    }

    fn intake(&mut self, source: &StreamSource) {
        match &source.frames {
            StreamFrames::Combined(frames) => {
                while let Some(frame) = frames.next_frame() {
                    let crop = frame.crop();
                    let picture = (crop.width, crop.height);
                    match (source.views)(frame.info().metadata).checked(picture) {
                        Ok(views) => {
                            self.refused = false;
                            self.queue.push(
                                Ready {
                                    frames: ReadyFrames::Combined(frame),
                                    views,
                                },
                                views.target_display_time,
                            );
                        }
                        Err(reason) => self.note_refused(reason),
                    }
                }
            }
            StreamFrames::Stereo([left, right]) => {
                for (side, decoder) in [(EyeSide::Left, left), (EyeSide::Right, right)] {
                    while let Some(frame) = decoder.next_frame() {
                        let metadata = frame.info().metadata;
                        let (matched, evicted) = self.pair.push(side, metadata, frame);
                        for _ in 0..evicted {
                            self.queue.skipped();
                        }
                        let Some(paired) = matched else {
                            continue;
                        };
                        for _ in 0..paired.dropped {
                            self.queue.skipped();
                        }
                        let [left_frame, right_frame] = paired.frames;
                        let left_crop = left_frame.crop();
                        let right_crop = right_frame.crop();
                        match (source.views)(paired.metadata).checked_stereo(
                            (left_crop.width, left_crop.height),
                            (right_crop.width, right_crop.height),
                        ) {
                            Ok(views) => {
                                self.refused = false;
                                self.queue.push(
                                    Ready {
                                        frames: ReadyFrames::Stereo([left_frame, right_frame]),
                                        views,
                                    },
                                    views.target_display_time,
                                );
                            }
                            Err(reason) => self.note_refused(reason),
                        }
                    }
                }
            }
            StreamFrames::Compressed(_)
            | StreamFrames::Direct { .. }
            | StreamFrames::DirectStereo { .. } => {}
        }
    }

    fn note_refused(&mut self, reason: &str) {
        if !self.refused {
            log::warn!("cranpose xr: the views of a streamed frame are refused: {reason}");
        }
        self.refused = true;
        self.queue.skipped();
    }
}

fn draw_frame(
    importer: &mut ExternalTexture,
    space_warp_pass: &mut SpaceWarpPass,
    formats: &DrawFormats,
    xr_session: &XrSession,
    stream: &mut Stream,
    ready: Ready,
) -> Result<(), String> {
    let Ready { frames, views } = ready;
    let eyes = [views.left, views.right];
    ensure_eye_targets(importer, formats.color, xr_session, &mut stream.eyes, eyes)?;
    let [Some(left), Some(right)] = &mut stream.eyes else {
        return Ok(());
    };
    let unwarps = eyes.map(|view| view.foveation.as_ref().map(FoveatedUnwarp::new));
    draw_swapchain_eyes(importer, &frames, &views, [left, right], &unwarps)?;

    if let (Some(sw), Some(mv_size), Some(depth_format)) = (
        views.space_warp,
        xr_session.space_warp_size(),
        formats.depth,
    ) {
        let mut ctx = SpaceWarpCtx {
            importer,
            pass_runner: space_warp_pass,
            xr_session,
            mv_size,
            depth_format,
        };
        draw_space_warp_eyes(&mut ctx, stream, &frames, &views, &unwarps, sw)?;
    } else {
        stream.space_warp_params = None;
    }
    stream.views = Some(views);
    stream.held = Some(frames);
    Ok(())
}

fn redraw_held(importer: &mut ExternalTexture, stream: &mut Stream) -> Result<(), String> {
    let (Some(frames), Some(views)) = (&stream.held, &stream.views) else {
        return Ok(());
    };
    let [Some(left), Some(right)] = &mut stream.eyes else {
        return Ok(());
    };
    let unwarps =
        [views.left, views.right].map(|view| view.foveation.as_ref().map(FoveatedUnwarp::new));
    draw_swapchain_eyes(importer, frames, views, [left, right], &unwarps)
}

fn draw_swapchain_eyes(
    importer: &mut ExternalTexture,
    frames: &ReadyFrames,
    views: &StreamedViews,
    eyes: [&mut EyeTarget; 2],
    unwarps: &[Option<FoveatedUnwarp>; 2],
) -> Result<(), String> {
    let [left, right] = eyes;
    let indices = [left.acquire()?, right.acquire()?];
    let [Some(left_target), Some(right_target)] =
        [left.targets.get(indices[0]), right.targets.get(indices[1])]
    else {
        return Err("a stream image with no target".into());
    };
    draw_color_eyes(
        importer,
        frames,
        views,
        [left, right],
        [left_target, right_target],
        unwarps,
    )?;
    left.release()?;
    right.release()?;
    Ok(())
}

fn draw_color_eyes(
    importer: &mut ExternalTexture,
    frames: &ReadyFrames,
    views: &StreamedViews,
    eyes: [&EyeTarget; 2],
    targets: [&Target; 2],
    unwarps: &[Option<FoveatedUnwarp>; 2],
) -> Result<(), String> {
    let pass = |target, eye: &EyeTarget, crop: CropRect, view: &StreamedView, unwarp| Pass {
        target,
        size: eye.size,
        part: [
            crop.x + view.rect.x,
            crop.y + view.rect.y,
            view.rect.width,
            view.rect.height,
        ],
        unwarp,
        sharpness: view
            .super_resolution
            .and_then(|sr| (sr.sharpness > 0.0).then_some(sr.sharpness)),
    };
    match frames {
        ReadyFrames::Combined(frame) => {
            let crop = frame.crop();
            importer.draw(
                frame.as_hardware_buffer_ptr(),
                frame.size(),
                &[
                    pass(targets[0], eyes[0], crop, &views.left, unwarps[0].as_ref()),
                    pass(targets[1], eyes[1], crop, &views.right, unwarps[1].as_ref()),
                ],
            )
        }
        ReadyFrames::Stereo([left_frame, right_frame]) => {
            importer.draw(
                left_frame.as_hardware_buffer_ptr(),
                left_frame.size(),
                &[pass(
                    targets[0],
                    eyes[0],
                    left_frame.crop(),
                    &views.left,
                    unwarps[0].as_ref(),
                )],
            )?;
            importer.draw(
                right_frame.as_hardware_buffer_ptr(),
                right_frame.size(),
                &[pass(
                    targets[1],
                    eyes[1],
                    right_frame.crop(),
                    &views.right,
                    unwarps[1].as_ref(),
                )],
            )
        }
    }
}

struct SpaceWarpCtx<'a> {
    importer: &'a ExternalTexture,
    pass_runner: &'a mut SpaceWarpPass,
    xr_session: &'a XrSession,
    mv_size: (u32, u32),
    depth_format: u32,
}

// Maximum display-time gap between consecutive frames for valid SpaceWarp extrapolation.
// Covers 36/40/45/60 Hz half-rate cadences while catching dropped-frame jumps at 60 Hz (33.3 ms).
const MAX_SPACE_WARP_GAP: Duration = Duration::from_millis(30);

fn draw_space_warp_eyes(
    ctx: &mut SpaceWarpCtx<'_>,
    stream: &mut Stream,
    frames: &ReadyFrames,
    views: &StreamedViews,
    unwarps: &[Option<FoveatedUnwarp>; 2],
    sw: SpaceWarp,
) -> Result<(), String> {
    for slot in &mut stream.space_warp_eyes {
        if slot.as_ref().is_none_or(|eye| eye.size != ctx.mv_size) {
            if let Some(old) = slot.take() {
                for target in old.targets {
                    SpaceWarpPass::delete_target(ctx.importer, target);
                }
            }
            *slot = Some(make_space_warp_eye(
                ctx.importer,
                ctx.xr_session,
                ctx.mv_size,
                ctx.depth_format,
            )?);
        }
    }
    let [Some(sw_l), Some(sw_r)] = &mut stream.space_warp_eyes else {
        return Ok(());
    };
    let idx_l = sw_l.acquire()?;
    let idx_r = sw_r.acquire()?;
    let (Some(target_l), Some(target_r)) = (sw_l.targets.get(idx_l), sw_r.targets.get(idx_r))
    else {
        return Err("SpaceWarp image with no target".into());
    };
    let discontinuous = stream.views.as_ref().is_some_and(|prev_views| {
        match (prev_views.target_display_time, views.target_display_time) {
            (Some(prev_t), Some(curr_t)) => {
                curr_t <= prev_t || curr_t.saturating_sub(prev_t) > MAX_SPACE_WARP_GAP
            }
            _ => false,
        }
    });
    let prev = (!sw.skip_frame && !discontinuous)
        .then(|| stream.held.as_ref().zip(stream.views.as_ref()))
        .flatten();
    let effective = run_motion_pass(ctx, prev, frames, views, [target_l, target_r], unwarps, sw)?;
    sw_l.release()?;
    sw_r.release()?;
    stream.space_warp_params = Some(effective);
    Ok(())
}

fn motion_pass_for<'a>(
    target: &'a MotionTarget,
    mv_size: (u32, u32),
    crop: CropRect,
    view: &StreamedView,
    prev_view: &StreamedView,
    unwarp: Option<&'a FoveatedUnwarp>,
    sw: SpaceWarp,
) -> MotionPass<'a> {
    MotionPass {
        target,
        size: mv_size,
        part: [
            crop.x + view.rect.x,
            crop.y + view.rect.y,
            view.rect.width,
            view.rect.height,
        ],
        unwarp,
        reproj: reprojection_homography(
            &prev_view.pose,
            &prev_view.fov,
            &view.pose,
            &view.fov,
            REFERENCE_PLANE_DEPTH,
        ),
        depth_gl: gl_depth_for_distance(REFERENCE_PLANE_DEPTH, sw.near_z, sw.far_z),
        depth_z_scale: ndc_z_scale(REFERENCE_PLANE_DEPTH, sw.near_z, sw.far_z),
    }
}

fn run_motion_pass(
    ctx: &mut SpaceWarpCtx<'_>,
    prev: Option<(&ReadyFrames, &StreamedViews)>,
    frames: &ReadyFrames,
    views: &StreamedViews,
    targets: [&MotionTarget; 2],
    unwarps: &[Option<FoveatedUnwarp>; 2],
    sw: SpaceWarp,
) -> Result<SpaceWarp, String> {
    match (prev, frames) {
        (
            Some((ReadyFrames::Combined(prev_frame), prev_views)),
            ReadyFrames::Combined(curr_frame),
        ) => {
            let crop = curr_frame.crop();
            let left = motion_pass_for(
                targets[0],
                ctx.mv_size,
                crop,
                &views.left,
                &prev_views.left,
                unwarps[0].as_ref(),
                sw,
            );
            let right = motion_pass_for(
                targets[1],
                ctx.mv_size,
                crop,
                &views.right,
                &prev_views.right,
                unwarps[1].as_ref(),
                sw,
            );
            ctx.pass_runner.draw(
                ctx.importer,
                curr_frame.as_hardware_buffer_ptr(),
                curr_frame.size(),
                prev_frame.as_hardware_buffer_ptr(),
                &[left, right],
            )?;
            Ok(sw)
        }
        (
            Some((ReadyFrames::Stereo([prev_l, prev_r]), prev_views)),
            ReadyFrames::Stereo([curr_l, curr_r]),
        ) => {
            let left = motion_pass_for(
                targets[0],
                ctx.mv_size,
                curr_l.crop(),
                &views.left,
                &prev_views.left,
                unwarps[0].as_ref(),
                sw,
            );
            ctx.pass_runner.draw(
                ctx.importer,
                curr_l.as_hardware_buffer_ptr(),
                curr_l.size(),
                prev_l.as_hardware_buffer_ptr(),
                &[left],
            )?;
            let right = motion_pass_for(
                targets[1],
                ctx.mv_size,
                curr_r.crop(),
                &views.right,
                &prev_views.right,
                unwarps[1].as_ref(),
                sw,
            );
            ctx.pass_runner.draw(
                ctx.importer,
                curr_r.as_hardware_buffer_ptr(),
                curr_r.size(),
                prev_r.as_hardware_buffer_ptr(),
                &[right],
            )?;
            Ok(sw)
        }
        _ => {
            let depth_gl = gl_depth_for_distance(REFERENCE_PLANE_DEPTH, sw.near_z, sw.far_z);
            SpaceWarpPass::clear(ctx.importer, targets[0], ctx.mv_size, depth_gl);
            SpaceWarpPass::clear(ctx.importer, targets[1], ctx.mv_size, depth_gl);
            Ok(SpaceWarp {
                skip_frame: true,
                ..sw
            })
        }
    }
}

fn create_swapchain(
    xr_session: &XrSession,
    format: u32,
    usage_flags: xr::SwapchainUsageFlags,
    size: (u32, u32),
) -> Result<xr::Swapchain<Api>, String> {
    xr_session
        .session
        .create_swapchain(&xr::SwapchainCreateInfo {
            create_flags: xr::SwapchainCreateFlags::EMPTY,
            usage_flags,
            format,
            sample_count: 1,
            width: size.0,
            height: size.1,
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        })
        .map_err(|error| format!("OpenXR stream swapchain of {size:?}: {error}"))
}

fn make_eye(
    importer: &ExternalTexture,
    format: u32,
    xr_session: &XrSession,
    size: (u32, u32),
) -> Result<EyeTarget, String> {
    let swapchain = create_swapchain(
        xr_session,
        format,
        xr::SwapchainUsageFlags::COLOR_ATTACHMENT | xr::SwapchainUsageFlags::SAMPLED,
        size,
    )?;
    let targets = swapchain
        .enumerate_images()
        .map_err(|error| format!("OpenXR stream swapchain images: {error}"))?
        .into_iter()
        .map(|name| importer.target(name))
        .collect::<Result<_, _>>()?;
    Ok(EyeTarget {
        swapchain,
        size,
        targets,
        shown: false,
    })
}

fn make_space_warp_eye(
    importer: &ExternalTexture,
    xr_session: &XrSession,
    size: (u32, u32),
    depth_format: u32,
) -> Result<SpaceWarpEye, String> {
    let motion = create_swapchain(
        xr_session,
        MOTION_VECTOR_FORMAT,
        xr::SwapchainUsageFlags::COLOR_ATTACHMENT | xr::SwapchainUsageFlags::SAMPLED,
        size,
    )?;
    let depth = create_swapchain(
        xr_session,
        depth_format,
        xr::SwapchainUsageFlags::DEPTH_STENCIL_ATTACHMENT | xr::SwapchainUsageFlags::SAMPLED,
        size,
    )?;
    let motion_names = motion
        .enumerate_images()
        .map_err(|error| format!("SpaceWarp motion swapchain images: {error}"))?;
    let depth_names = depth
        .enumerate_images()
        .map_err(|error| format!("SpaceWarp depth swapchain images: {error}"))?;
    let depth_count = depth_names.len();
    let mut targets = Vec::with_capacity(motion_names.len() * depth_count);
    for &m in &motion_names {
        for &d in &depth_names {
            targets.push(SpaceWarpPass::target(importer, m, d)?);
        }
    }
    Ok(SpaceWarpEye {
        motion,
        depth,
        size,
        depth_count,
        targets,
        shown: false,
    })
}

pub(super) fn ensure_eye_targets(
    importer: &ExternalTexture,
    color_format: u32,
    xr_session: &XrSession,
    slots: &mut [Option<EyeTarget>; 2],
    eyes: [StreamedView; 2],
) -> Result<(), String> {
    for (slot, view) in slots.iter_mut().zip(eyes) {
        let size = view.output_size();
        if slot.as_ref().is_none_or(|eye| eye.size != size) {
            if let Some(old) = slot.take() {
                for target in old.targets {
                    importer.delete_target(target);
                }
            }
            *slot = Some(make_eye(importer, color_format, xr_session, size)?);
        }
    }
    Ok(())
}

impl EyeTarget {
    pub(super) fn size(&self) -> (u32, u32) {
        self.size
    }

    pub(super) fn target_at(&self, index: usize) -> Option<&Target> {
        self.targets.get(index)
    }

    pub(super) fn acquire(&mut self) -> Result<usize, String> {
        let index = self
            .swapchain
            .acquire_image()
            .map_err(|error| format!("OpenXR stream acquire: {error}"))?;
        self.swapchain
            .wait_image(xr::Duration::INFINITE)
            .map_err(|error| format!("OpenXR stream wait image: {error}"))?;
        Ok(index as usize)
    }

    pub(super) fn release(&mut self) -> Result<(), String> {
        self.swapchain
            .release_image()
            .map_err(|error| format!("OpenXR stream release: {error}"))?;
        self.shown = true;
        Ok(())
    }
}

impl SpaceWarpEye {
    fn acquire(&mut self) -> Result<usize, String> {
        let m = self
            .motion
            .acquire_image()
            .map_err(|error| format!("SpaceWarp motion acquire: {error}"))?;
        self.motion
            .wait_image(xr::Duration::INFINITE)
            .map_err(|error| format!("SpaceWarp motion wait: {error}"))?;
        let d = self
            .depth
            .acquire_image()
            .map_err(|error| format!("SpaceWarp depth acquire: {error}"))?;
        self.depth
            .wait_image(xr::Duration::INFINITE)
            .map_err(|error| format!("SpaceWarp depth wait: {error}"))?;
        Ok((m as usize) * self.depth_count + (d as usize))
    }

    fn release(&mut self) -> Result<(), String> {
        self.motion
            .release_image()
            .map_err(|error| format!("SpaceWarp motion release: {error}"))?;
        self.depth
            .release_image()
            .map_err(|error| format!("SpaceWarp depth release: {error}"))?;
        self.shown = true;
        Ok(())
    }
}

fn projection_eye<'a>(
    eye: &'a EyeTarget,
    view: &StreamedView,
    space_warp: Option<(&'a SpaceWarpEye, SpaceWarp)>,
) -> ProjectionEye<'a> {
    ProjectionEye {
        swapchain: &eye.swapchain,
        size: eye.size,
        rect: None,
        pose: view.pose,
        fov: view.fov,
        depth: None,
        space_warp: space_warp.map(|(sw, params)| EyeSpaceWarp {
            motion_swapchain: &sw.motion,
            depth_swapchain: &sw.depth,
            size: sw.size,
            params,
        }),
    }
}
