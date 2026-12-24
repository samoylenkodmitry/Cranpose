use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, FrameUpdateResult};
#[cfg(feature = "renderer-wgpu")]
use cranpose_render_common::Renderer;
#[cfg(feature = "renderer-wgpu")]
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use web_sys::HtmlCanvasElement;

#[cfg(feature = "renderer-wgpu")]
use super::backend_preference::{probe_webgpu_status, raw_probe_webgl2};
#[cfg(feature = "renderer-pixels")]
use super::{
    backend_preference::CpuFallbackReason,
    pixels_presenter::{PixelsCanvasPresenter, PixelsPresentOutcome, open_2d_context},
};
use super::{
    backend_preference::{
        ResolvedWebBackend, WebBackendPreference, requested_web_backend, resolve_web_backend,
    },
    renderer::WebRenderer,
};
#[cfg(feature = "renderer-wgpu")]
use super::{
    canvas_presenter::{CanvasPresenter, CanvasPresenterArgs, WebPresentResult},
    device_loss::{Recovery, WebDeviceLoss},
    wgpu_host::{self, WgpuStart},
};
use crate::app_launcher::AppSettings;
#[cfg(feature = "renderer-wgpu")]
use crate::wgpu_surface::PresentStep;

pub(super) struct CanvasMetrics {
    pub(super) css: (u32, u32),
    pub(super) buffer: (u32, u32),
    pub(super) render_scale: f64,
    pub(super) scale_factor: f64,
}

pub(super) enum BackendStart {
    #[cfg(feature = "renderer-wgpu")]
    Wgpu(WgpuStart),
    #[cfg(feature = "renderer-pixels")]
    Pixels {
        renderer: WebRenderer,
        presenter: Rc<PixelsCanvasPresenter>,
        width: u32,
        height: u32,
        scale: f64,
    },
}

pub(super) enum WebReshapeTarget {
    #[cfg(feature = "renderer-wgpu")]
    Wgpu {
        surface: Rc<wgpu::Surface<'static>>,
        surface_config: Rc<RefCell<wgpu::SurfaceConfiguration>>,
    },
    #[cfg(feature = "renderer-pixels")]
    Pixels(Rc<PixelsCanvasPresenter>),
}

pub(super) enum PresenterHandles {
    #[cfg(feature = "renderer-wgpu")]
    Wgpu {
        surface: Rc<wgpu::Surface<'static>>,
        surface_config: Rc<RefCell<wgpu::SurfaceConfiguration>>,
        device_loss: Rc<WebDeviceLoss>,
        landing: Rc<super::pipeline_landing::PipelineLanding>,
    },
    #[cfg(feature = "renderer-pixels")]
    Pixels(Rc<PixelsCanvasPresenter>),
}

pub(super) struct UnpackedBackend {
    pub(super) renderer: WebRenderer,
    pub(super) actual_width: u32,
    pub(super) actual_height: u32,
    pub(super) effective_scale: f64,
    pub(super) reshape_target: WebReshapeTarget,
    pub(super) presenter_handles: PresenterHandles,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WebFramePresent {
    Visible,
    NotVisible,
}

pub(super) enum WebPresenter {
    #[cfg(feature = "renderer-wgpu")]
    Wgpu {
        presenter: Rc<CanvasPresenter>,
        device_loss: Rc<WebDeviceLoss>,
        recovery: Rc<Recovery>,
    },
    #[cfg(feature = "renderer-pixels")]
    Pixels {
        presenter: Rc<PixelsCanvasPresenter>,
        request_frame: Rc<dyn Fn()>,
    },
}

impl WebPresenter {
    pub(super) fn present_if_needed(
        &self,
        app: &Rc<RefCell<AppShell<WebRenderer>>>,
        update_result: FrameUpdateResult,
        frame_started_at: web_time::Instant,
    ) -> WebFramePresent {
        match self {
            #[cfg(feature = "renderer-wgpu")]
            Self::Wgpu {
                presenter,
                device_loss,
                recovery,
            } => {
                let step = presenter.present_step(app, update_result);
                device_loss.recover(recovery);
                if device_loss.paused() {
                    return WebFramePresent::NotVisible;
                }
                match step {
                    Some(PresentStep::Present) => match presenter.present(app, frame_started_at) {
                        WebPresentResult::Visible => {
                            device_loss.presented();
                            return WebFramePresent::Visible;
                        }
                        WebPresentResult::Hidden => device_loss.presented(),
                        WebPresentResult::NotPresented => {}
                    },
                    Some(PresentStep::Shown | PresentStep::Unasked) => {
                        app.borrow_mut().renderer().end_unchanged_frame();
                    }
                    None => {}
                }
                WebFramePresent::NotVisible
            }
            #[cfg(feature = "renderer-pixels")]
            Self::Pixels {
                presenter,
                request_frame,
            } => {
                if !presenter.presents(update_result) {
                    return WebFramePresent::NotVisible;
                }
                match presenter.present(app, frame_started_at) {
                    PixelsPresentOutcome::Presented => WebFramePresent::Visible,
                    PixelsPresentOutcome::RetryUpload => {
                        request_frame();
                        WebFramePresent::NotVisible
                    }
                    PixelsPresentOutcome::Skipped => WebFramePresent::NotVisible,
                }
            }
        }
    }
}

#[cfg(feature = "renderer-wgpu")]
fn replace_canvas(canvas: &mut HtmlCanvasElement) {
    // A canvas bound to one rendering context type cannot switch to another
    // (for example WebGPU to WebGL2 or 2D) per the HTML canvas spec; swap in a
    // fresh clone keeping id, attributes, and inline styles intact.
    if let Ok(cloned) = canvas.clone_node_with_deep(false)
        && let Ok(fresh) = cloned.dyn_into::<HtmlCanvasElement>()
        && let Some(parent) = canvas.parent_node()
        && parent.replace_child(&fresh, canvas).is_ok()
    {
        *canvas = fresh;
    }
}

#[cfg(feature = "renderer-pixels")]
fn start_pixels(
    canvas: &HtmlCanvasElement,
    settings: &AppSettings,
    preference: WebBackendPreference,
    reason: CpuFallbackReason,
    metrics: &CanvasMetrics,
    surface_dirty: Rc<Cell<bool>>,
) -> Result<BackendStart, JsValue> {
    let (buffer_width, buffer_height) = metrics.buffer;
    canvas.set_width(buffer_width);
    canvas.set_height(buffer_height);
    let context = match open_2d_context(canvas) {
        Ok(context) => context,
        Err(error) => {
            let (webgpu, webgl2) = match reason {
                CpuFallbackReason::NoGpu { webgpu, webgl2 } => (webgpu, webgl2),
                CpuFallbackReason::Requested => {
                    let detail = JsValue::from_str(&format!("error:{error:?}"));
                    (detail.clone(), detail)
                }
            };
            return Err(super::no_gpu::show_startup_error(
                canvas,
                preference.query_name(),
                &webgpu,
                &webgl2,
            ));
        }
    };
    let (css_width, css_height) = metrics.css;
    let _ = canvas.set_attribute("data-cranpose-backend", "cpu");
    log::info!(
        "Web backend preference={preference:?}, selected backend=Cpu, css={css_width}x{css_height}, buffer={buffer_width}x{buffer_height}, effective_scale={:.2}, device_scale={:.2}",
        metrics.render_scale,
        metrics.scale_factor
    );
    super::no_gpu::show_cpu_notice(canvas, &reason);
    let fonts = settings.resolve_fonts();
    let renderer = WebRenderer::pixels(cranpose_render_pixels::PixelsRenderer::with_text_fonts(
        fonts,
    ));
    let presenter = Rc::new(PixelsCanvasPresenter::new(
        context,
        (buffer_width, buffer_height),
        metrics.render_scale as f32,
        surface_dirty,
    ));
    Ok(BackendStart::Pixels {
        renderer,
        presenter,
        width: buffer_width,
        height: buffer_height,
        scale: metrics.render_scale,
    })
}

#[cfg(feature = "renderer-wgpu")]
struct WgpuRecoveryContext<'a> {
    settings: &'a AppSettings,
    metrics: &'a CanvasMetrics,
    #[cfg(feature = "renderer-pixels")]
    surface_dirty: &'a Rc<Cell<bool>>,
}

#[cfg(feature = "renderer-wgpu")]
async fn recover_wgpu_start_error(
    ctx: &WgpuRecoveryContext<'_>,
    canvas: &mut HtmlCanvasElement,
    preference: WebBackendPreference,
    resolved: ResolvedWebBackend,
    error: JsValue,
) -> Result<BackendStart, JsValue> {
    let (webgpu_detail, webgl2_detail) = match resolved {
        ResolvedWebBackend::WebGpu => {
            if preference != WebBackendPreference::Auto {
                return Err(error);
            }
            let webgpu_detail = JsValue::from_str(&format!("error:{error:?}"));
            let probe = raw_probe_webgl2();
            let webgl2_detail = if probe == "ok" {
                log::warn!("WebGPU startup failed after probe ({error:?}); falling back to WebGL2");
                replace_canvas(canvas);
                let gl = ResolvedWebBackend::Gl {
                    webgpu: Some(webgpu_detail.clone()),
                };
                match wgpu_host::start(canvas, ctx.settings, preference, &gl, ctx.metrics).await {
                    Ok(wgpu) => return Ok(BackendStart::Wgpu(wgpu)),
                    Err(gl_error) => JsValue::from_str(&format!("error:{gl_error:?}")),
                }
            } else {
                probe
            };
            (webgpu_detail, webgl2_detail)
        }
        ResolvedWebBackend::Gl { webgpu } => {
            replace_canvas(canvas);
            let probe = raw_probe_webgl2();
            let webgl2_detail = if probe == "ok" {
                JsValue::from_str(&format!("error:{error:?}"))
            } else {
                probe
            };
            let webgpu_detail = match webgpu {
                Some(status) => status,
                None => probe_webgpu_status(preference).await,
            };
            (webgpu_detail, webgl2_detail)
        }
        #[cfg(feature = "renderer-pixels")]
        ResolvedWebBackend::Cpu(_) => return Err(error),
    };

    if preference == WebBackendPreference::Auto {
        #[cfg(feature = "renderer-pixels")]
        {
            log::warn!("GPU startup failed ({error:?}); falling back to CPU renderer");
            replace_canvas(canvas);
            return start_pixels(
                canvas,
                ctx.settings,
                preference,
                CpuFallbackReason::NoGpu {
                    webgpu: webgpu_detail,
                    webgl2: webgl2_detail,
                },
                ctx.metrics,
                Rc::clone(ctx.surface_dirty),
            );
        }
    }

    Err(super::no_gpu::show_startup_error(
        canvas,
        preference.query_name(),
        &webgpu_detail,
        &webgl2_detail,
    ))
}

pub(super) async fn start_backend(
    window: &web_sys::Window,
    canvas: &mut HtmlCanvasElement,
    settings: &AppSettings,
    metrics: CanvasMetrics,
    surface_dirty: &Rc<Cell<bool>>,
) -> Result<BackendStart, JsValue> {
    let started = open_backend(window, canvas, settings, metrics, surface_dirty).await;
    #[cfg(feature = "renderer-wgpu")]
    super::first_screen_webgpu::app_started(
        matches!(&started, Ok(BackendStart::Wgpu(wgpu)) if wgpu.landing.draws_on_webgpu()),
    );
    started
}

async fn open_backend(
    #[allow(unused_variables, reason = "only needed when wgpu feature is enabled")]
    window: &web_sys::Window,
    canvas: &mut HtmlCanvasElement,
    settings: &AppSettings,
    metrics: CanvasMetrics,
    #[allow(
        unused_variables,
        reason = "only needed when renderer-pixels feature is enabled"
    )]
    surface_dirty: &Rc<Cell<bool>>,
) -> Result<BackendStart, JsValue> {
    let preference = requested_web_backend(window);
    let resolved = resolve_web_backend(canvas, preference).await?;
    match resolved {
        #[cfg(feature = "renderer-wgpu")]
        ResolvedWebBackend::WebGpu | ResolvedWebBackend::Gl { .. } => {
            match wgpu_host::start(canvas, settings, preference, &resolved, &metrics).await {
                Ok(wgpu) => Ok(BackendStart::Wgpu(wgpu)),
                Err(error) => {
                    let ctx = WgpuRecoveryContext {
                        settings,
                        metrics: &metrics,
                        #[cfg(feature = "renderer-pixels")]
                        surface_dirty,
                    };
                    recover_wgpu_start_error(&ctx, canvas, preference, resolved, error).await
                }
            }
        }
        #[cfg(feature = "renderer-pixels")]
        ResolvedWebBackend::Cpu(reason) => start_pixels(
            canvas,
            settings,
            preference,
            reason,
            &metrics,
            Rc::clone(surface_dirty),
        ),
    }
}

pub(super) fn unpack_started(started: BackendStart) -> UnpackedBackend {
    match started {
        #[cfg(feature = "renderer-wgpu")]
        BackendStart::Wgpu(wgpu) => UnpackedBackend {
            renderer: wgpu.renderer,
            actual_width: wgpu.actual_width,
            actual_height: wgpu.actual_height,
            effective_scale: wgpu.effective_scale,
            reshape_target: WebReshapeTarget::Wgpu {
                surface: Rc::clone(&wgpu.surface),
                surface_config: Rc::clone(&wgpu.surface_config),
            },
            presenter_handles: PresenterHandles::Wgpu {
                surface: wgpu.surface,
                surface_config: wgpu.surface_config,
                device_loss: wgpu.device_loss,
                landing: wgpu.landing,
            },
        },
        #[cfg(feature = "renderer-pixels")]
        BackendStart::Pixels {
            renderer,
            presenter,
            width,
            height,
            scale,
        } => UnpackedBackend {
            renderer,
            actual_width: width,
            actual_height: height,
            effective_scale: scale,
            reshape_target: WebReshapeTarget::Pixels(Rc::clone(&presenter)),
            presenter_handles: PresenterHandles::Pixels(presenter),
        },
    }
}

pub(super) fn build_presenter(
    handles: PresenterHandles,
    #[allow(unused_variables, reason = "only wgpu drills device loss on window")]
    window: &web_sys::Window,
    #[allow(unused_variables, reason = "only wgpu watches canvas context loss")]
    canvas: &HtmlCanvasElement,
    #[allow(unused_variables, reason = "only wgpu presenter needs weak app handle")] app: &Rc<
        RefCell<AppShell<WebRenderer>>,
    >,
    #[allow(
        unused_variables,
        reason = "pixels presenter already holds surface_dirty"
    )]
    surface_dirty: &Rc<Cell<bool>>,
    request_frame: &Rc<dyn Fn()>,
    #[allow(
        unused_variables,
        reason = "only wgpu async pipeline landing presents outside rAF"
    )]
    on_visible_outside_raf: &Rc<dyn Fn()>,
) -> Result<WebPresenter, JsValue> {
    match handles {
        #[cfg(feature = "renderer-wgpu")]
        PresenterHandles::Wgpu {
            surface,
            surface_config,
            device_loss,
            landing,
        } => {
            let recovery = Rc::new(Recovery {
                app: Rc::clone(app),
                surface: Rc::clone(&surface),
                config: Rc::clone(&surface_config),
                surface_dirty: Rc::clone(surface_dirty),
                request_frame: Rc::clone(request_frame),
                landing: Rc::clone(&landing),
            });
            device_loss.watch_canvas(canvas, &recovery)?;
            device_loss.schedule_drill(window, canvas);
            let presenter = CanvasPresenter::new(CanvasPresenterArgs {
                surface,
                config: surface_config,
                dirty: Rc::clone(surface_dirty),
                request_frame: Rc::clone(request_frame),
                on_visible_outside_raf: Rc::clone(on_visible_outside_raf),
                landing,
                device_loss: Rc::clone(&device_loss),
                app: Rc::downgrade(app),
            });
            if let Some(wgpu) = app.borrow_mut().renderer().as_wgpu() {
                let weak_app = Rc::downgrade(app);
                let dirty = Rc::clone(surface_dirty);
                let request_frame = Rc::clone(request_frame);
                wgpu.set_submit_settled_waker(move || {
                    let Some(app) = weak_app.upgrade() else {
                        return;
                    };
                    let Ok(mut app) = app.try_borrow_mut() else {
                        dirty.set(true);
                        request_frame();
                        return;
                    };
                    let needs_redraw = app
                        .renderer()
                        .as_wgpu()
                        .is_some_and(cranpose_render_wgpu::WgpuRenderer::settle_pending_submits);
                    if needs_redraw {
                        dirty.set(true);
                        request_frame();
                    }
                });
            }
            Ok(WebPresenter::Wgpu {
                presenter,
                device_loss,
                recovery,
            })
        }
        #[cfg(feature = "renderer-pixels")]
        PresenterHandles::Pixels(presenter) => Ok(WebPresenter::Pixels {
            presenter,
            request_frame: Rc::clone(request_frame),
        }),
    }
}
