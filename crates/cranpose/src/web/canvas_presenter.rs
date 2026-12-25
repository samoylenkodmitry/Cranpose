use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, FrameUpdateResult};
use cranpose_render_common::Renderer;

use super::{device_loss::WebDeviceLoss, pipeline_landing::PipelineLanding, renderer::WebRenderer};
use crate::wgpu_surface::{
    PresentStep, ShowsScene, SurfaceFrame, SurfaceRenderAction, current_surface_texture,
    render_surface_frame, surface_present_step, surface_render_action, surface_view,
};

impl ShowsScene for WebRenderer {
    fn shows_scene_at(&mut self, width: u32, height: u32) -> bool {
        self.as_wgpu()
            .is_some_and(|renderer| renderer.shows_scene(width, height))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WebPresentResult {
    Visible,
    Hidden,
    NotPresented,
}

pub(crate) struct CanvasPresenterArgs {
    pub(crate) surface: Rc<wgpu::Surface<'static>>,
    pub(crate) config: Rc<RefCell<wgpu::SurfaceConfiguration>>,
    pub(crate) dirty: Rc<Cell<bool>>,
    pub(crate) request_frame: Rc<dyn Fn()>,
    pub(crate) on_visible_outside_raf: Rc<dyn Fn()>,
    pub(crate) landing: Rc<PipelineLanding>,
    pub(crate) device_loss: Rc<WebDeviceLoss>,
    pub(crate) app: std::rc::Weak<RefCell<AppShell<WebRenderer>>>,
}

// Draws frames into the canvas.
pub(crate) struct CanvasPresenter {
    surface: Rc<wgpu::Surface<'static>>,
    config: Rc<RefCell<wgpu::SurfaceConfiguration>>,
    // Whether the canvas shows less than the app holds.
    dirty: Rc<Cell<bool>>,
    request_frame: Rc<dyn Fn()>,
    landing: Rc<PipelineLanding>,
    device_loss: Rc<WebDeviceLoss>,
    app: std::rc::Weak<RefCell<AppShell<WebRenderer>>>,
    // Asks for a frame that draws again.
    redraw: Rc<dyn Fn()>,
    // Whether the GPU memory budget was refreshed from browser limits after
    // the first visible present.
    budget_refreshed: Cell<bool>,
    // Draws the app's current frame at once, outside an animation frame:
    // once the pipelines left out of a first frame landed, the frame drawn
    // with them shows without waiting for the next animation frame and the
    // update that runs first.
    draw_now: Rc<dyn Fn()>,
}

impl CanvasPresenter {
    pub(crate) fn new(args: CanvasPresenterArgs) -> Rc<Self> {
        let CanvasPresenterArgs {
            surface,
            config,
            dirty,
            request_frame,
            on_visible_outside_raf,
            landing,
            device_loss,
            app,
        } = args;
        let redraw: Rc<dyn Fn()> = {
            let dirty = Rc::clone(&dirty);
            let request_frame = Rc::clone(&request_frame);
            Rc::new(move || {
                dirty.set(true);
                request_frame();
            })
        };
        Rc::new_cyclic(|presenter: &std::rc::Weak<Self>| {
            let presenter = std::rc::Weak::clone(presenter);
            let request_redraw = Rc::clone(&redraw);
            let draw_now: Rc<dyn Fn()> = {
                let app = std::rc::Weak::clone(&app);
                let on_visible_outside_raf = Rc::clone(&on_visible_outside_raf);
                Rc::new(move || match (presenter.upgrade(), app.upgrade()) {
                    (Some(presenter), Some(app)) if app.try_borrow_mut().is_ok() => {
                        if presenter.present(&app, web_time::Instant::now())
                            == WebPresentResult::Visible
                        {
                            on_visible_outside_raf();
                        }
                    }
                    _ => request_redraw(),
                })
            };
            Self {
                surface,
                config,
                dirty,
                request_frame,
                landing,
                device_loss,
                app,
                redraw,
                budget_refreshed: Cell::new(false),
                draw_now,
            }
        })
    }

    // What the frame after `update` of `app` does with the canvas: it
    // presents when the canvas shows less than the app holds, or the update
    // changed what it draws. `None` while the first frame waits for the
    // pipelines compiled so far, and while a first frame that showed none of
    // itself waits for the pipelines left out of it. No frame asks then
    // whether the canvas shows the scene: the question builds the frame's
    // packet.
    pub(crate) fn present_step(
        &self,
        app: &RefCell<AppShell<WebRenderer>>,
        update: FrameUpdateResult,
    ) -> Option<PresentStep> {
        self.landing.may_draw().then(|| {
            surface_present_step(
                self.dirty.get(),
                update.visual_changed,
                &mut app.borrow_mut().primary(),
            )
        })
    }

    // Draws `app` into the canvas's next image and presents it, or
    // reconfigures a surface the browser reports lost. The first frame waits
    // until the page holds the pipelines compiled so far. A first frame that
    // left out draws presents what it clears to.
    // The canvas keeps that while its pipelines compile. A presented frame
    // counts in the frame statistics from `started_at`.
    pub(crate) fn present(
        &self,
        app: &RefCell<AppShell<WebRenderer>>,
        started_at: web_time::Instant,
    ) -> WebPresentResult {
        if self.landing.check_failed_pipelines()
            || !self.landing.may_draw()
            || self.landing.yields_first_frame(&self.draw_now)
        {
            return WebPresentResult::NotPresented;
        }
        {
            let mut app_mut = app.borrow_mut();
            if app_mut.renderer().scene().root_layer().is_none() {
                return WebPresentResult::NotPresented;
            }
            if app_mut
                .renderer()
                .as_wgpu()
                .is_some_and(cranpose_render_wgpu::WgpuRenderer::defer_frame_if_submit_queue_full)
            {
                self.dirty.set(true);
                return WebPresentResult::NotPresented;
            }
        }
        let config = self.config.borrow();
        match current_surface_texture(&self.surface, "web") {
            SurfaceFrame::Ready(output) => {
                let size = (output.texture.width(), output.texture.height());
                let (action, deferred, hides) = {
                    let mut app_mut = app.borrow_mut();
                    let Some(wgpu_renderer) = app_mut.renderer().as_wgpu() else {
                        return WebPresentResult::NotPresented;
                    };
                    self.landing.begin_frame(wgpu_renderer);
                    let result = render_surface_frame(wgpu_renderer, &output, config.format, size);
                    let deferred = matches!(
                        result,
                        Ok(cranpose_render_wgpu::PresentOutcome::Cancelled(
                            cranpose_render_wgpu::CancelReason::SubmitQueueFull
                        ))
                    );
                    let action = surface_render_action(result, wgpu_renderer.try_device(), "web");
                    let mut hides = false;
                    if action == SurfaceRenderAction::Present {
                        hides = self.landing.end_frame(&self.redraw, &self.draw_now);
                        if hides {
                            wgpu_renderer.hide_drawn_frame(&surface_view(&output, config.format));
                        }
                        self.landing.persist_caches(wgpu_renderer);
                        self.landing.schedule_quiet_cache_save(&self.app);
                        wgpu_renderer.present(output);
                        if !hides {
                            if !self.budget_refreshed.replace(true) {
                                crate::gpu_memory_budget::refresh(wgpu_renderer);
                            }
                            self.landing.warm_visited_after_first_present(wgpu_renderer);
                        }
                        app_mut.record_presented_frame(started_at, web_time::Instant::now());
                    }
                    (action, deferred, hides)
                };
                self.dirty.set(matches!(
                    action,
                    SurfaceRenderAction::Retry | SurfaceRenderAction::WaitForRecovery
                ));
                if (action == SurfaceRenderAction::Retry && !deferred)
                    || (action == SurfaceRenderAction::WaitForRecovery
                        && self.device_loss.note_if_device_invalid())
                {
                    (self.request_frame)();
                }
                present_result(action, hides)
            }
            SurfaceFrame::Reconfigure => {
                self.reconfigure_surface(app, &config);
                WebPresentResult::NotPresented
            }
            SurfaceFrame::Skip => {
                self.dirty.set(true);
                if self.device_loss.note_if_device_invalid() {
                    (self.request_frame)();
                }
                WebPresentResult::NotPresented
            }
        }
    }

    fn reconfigure_surface(
        &self,
        app: &RefCell<AppShell<WebRenderer>>,
        config: &wgpu::SurfaceConfiguration,
    ) {
        self.dirty.set(true);
        if self.device_loss.note_if_device_invalid() {
            (self.request_frame)();
            return;
        }
        {
            let mut app_mut = app.borrow_mut();
            if let Some(device) = app_mut.renderer().as_wgpu().and_then(|r| r.try_device()) {
                self.surface.configure(device, config);
            } else {
                log::error!("web surface reconfigure skipped: GPU renderer is not initialized");
            }
        }
        (self.request_frame)();
    }
}

fn present_result(action: SurfaceRenderAction, hides: bool) -> WebPresentResult {
    if action != SurfaceRenderAction::Present {
        WebPresentResult::NotPresented
    } else if hides {
        WebPresentResult::Hidden
    } else {
        WebPresentResult::Visible
    }
}
