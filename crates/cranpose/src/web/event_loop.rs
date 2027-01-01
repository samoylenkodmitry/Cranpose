use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, FrameSchedule, PlatformFrameDriver, default_root_key};
use cranpose_platform_web::WebPlatform;
use wasm_bindgen::{JsCast, prelude::*};
use web_sys::{HtmlCanvasElement, PointerEvent};

#[cfg(feature = "renderer-wgpu")]
use super::backend_host::BackendStart;
use super::{
    accessibility_options::initial_display_scale,
    backend_host::{
        CanvasMetrics, WebFramePresent, WebReshapeTarget, build_presenter, start_backend,
        unpack_started,
    },
    renderer::WebRenderer,
};
use crate::app_launcher::AppSettings;

type RenderLoop = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;

type ReshapeFn = Rc<dyn Fn(Option<(f32, f32)>)>;

fn canvas_window(canvas: &HtmlCanvasElement, page: &web_sys::Window) -> web_sys::Window {
    canvas
        .owner_document()
        .and_then(|document| document.default_view())
        .unwrap_or_else(|| page.clone())
}

fn resize_floating_window(host: &web_sys::Window, width: f32, height: f32) -> bool {
    let measure = |value: Result<JsValue, JsValue>| value.ok().and_then(|value| value.as_f64());
    let (Some(outer_width), Some(outer_height), Some(inner_width), Some(inner_height)) = (
        measure(host.outer_width()),
        measure(host.outer_height()),
        measure(host.inner_width()),
        measure(host.inner_height()),
    ) else {
        return false;
    };
    let (window_width, window_height) = super::floating_window::outer_size_for_inner(
        (width, height),
        (outer_width, outer_height),
        (inner_width, inner_height),
    );
    match host.resize_to(window_width, window_height) {
        Ok(()) => true,
        Err(error) => {
            log::debug!("the floating window waits for a gesture to resize: {error:?}");
            false
        }
    }
}

fn is_floating(host: &web_sys::Window, page: &web_sys::Window) -> bool {
    AsRef::<JsValue>::as_ref(host) != AsRef::<JsValue>::as_ref(page)
}

fn apply_requested_canvas_size(
    canvas: &HtmlCanvasElement,
    page: &web_sys::Window,
    (width, height): (f32, f32),
    owed: &Cell<Option<(f32, f32)>>,
) {
    let host = canvas_window(canvas, page);
    if is_floating(&host, page) {
        // A floating window's canvas fills the window. The window takes the
        // size, and the canvas follows it; a window that may not resize yet
        // owes it, and the canvas goes on filling it meanwhile rather than
        // shrinking inside it.
        let resized = resize_floating_window(&host, width, height);
        owed.set((!resized).then_some((width, height)));
        return;
    }
    if let Some(html_element) = canvas.dyn_ref::<web_sys::HtmlElement>() {
        let style = html_element.style();
        let _ = style.set_property("width", &format!("{width}px"));
        let _ = style.set_property("height", &format!("{height}px"));
    }
    owed.set(None);
}

fn resize_owed_floating_window(
    canvas: &HtmlCanvasElement,
    page: &web_sys::Window,
    owed: &Cell<Option<(f32, f32)>>,
) {
    let Some((width, height)) = owed.get() else {
        return;
    };
    let host = canvas_window(canvas, page);
    if !is_floating(&host, page) || resize_floating_window(&host, width, height) {
        owed.set(None);
    }
}

fn resize_owed_on_release(
    canvas: &HtmlCanvasElement,
    page: &web_sys::Window,
    owed: Rc<Cell<Option<(f32, f32)>>>,
) -> Result<(), JsValue> {
    let on_release = {
        let canvas = canvas.clone();
        let page = page.clone();
        Closure::wrap(Box::new(move |_event: PointerEvent| {
            resize_owed_floating_window(&canvas, &page, &owed);
        }) as Box<dyn FnMut(PointerEvent)>)
    };
    canvas.add_event_listener_with_callback("pointerup", on_release.as_ref().unchecked_ref())?;
    on_release.forget();
    Ok(())
}

// The canvas's CSS size as laid out, fractions included: at a device pixel
// ratio of 1.5 a canvas is seldom a whole number of CSS pixels, and the
// rounded `clientWidth` would size its buffer a pixel short.
fn canvas_css_size(canvas: &HtmlCanvasElement) -> (f64, f64) {
    let rect = canvas.get_bounding_client_rect();
    (rect.width().max(1.0), rect.height().max(1.0))
}

pub(crate) fn web_modifiers(event: &web_sys::MouseEvent) -> cranpose_app_shell::Modifiers {
    cranpose_app_shell::Modifiers {
        shift: event.shift_key(),
        ctrl: event.ctrl_key(),
        alt: event.alt_key(),
        meta: event.meta_key(),
    }
}

#[derive(Default)]
struct WebFrameTimer {
    generation: Cell<u64>,
    pending: Cell<bool>,
}

struct WebPlatformFrameDriver<'a> {
    frame_timer: &'a Rc<WebFrameTimer>,
    frame_pending: &'a Rc<Cell<bool>>,
    render_loop: &'a RenderLoop,
}

impl WebPlatformFrameDriver<'_> {
    fn also_wake_at(&self, schedule: FrameSchedule, wake: Option<web_time::Instant>) {
        let Some(wake) = wake else {
            return;
        };
        if schedule.needs_frame
            || schedule.needs_update
            || schedule
                .next_deadline
                .is_some_and(|deadline| deadline <= wake)
        {
            return;
        }
        self.clear_wake();
        self.request_wake_at(wake);
    }
}

impl PlatformFrameDriver for WebPlatformFrameDriver<'_> {
    fn request_frame(&self) {
        request_web_frame(self.frame_pending, self.render_loop, Some(self.frame_timer));
    }

    fn request_wake_at(&self, deadline: web_time::Instant) {
        request_web_frame_at_deadline(
            self.frame_timer,
            deadline,
            self.frame_pending,
            self.render_loop,
        );
    }

    fn clear_wake(&self) {
        clear_web_frame_wake(self.frame_timer);
    }
}

fn apply_canvas_inline_styles(
    canvas: &HtmlCanvasElement,
    settings: &AppSettings,
) -> Result<(), JsValue> {
    if let Some(html_element) = canvas.dyn_ref::<web_sys::HtmlElement>() {
        let style = html_element.style();
        for (property, value) in
            super::canvas_layout::canvas_inline_styles(settings.web_fill_viewport)
        {
            style.set_property(property, value)?;
        }
    }
    Ok(())
}

fn read_initial_system_theme(
    window: &web_sys::Window,
    platform_env: &crate::platform_env::PlatformEnvironment,
) -> Option<web_sys::MediaQueryList> {
    let query = window
        .match_media("(prefers-color-scheme: dark)")
        .ok()
        .flatten()?;
    platform_env.set_system_theme(system_theme(&query));
    Some(query)
}

fn system_theme(query: &web_sys::MediaQueryList) -> cranpose_services::SystemTheme {
    if query.matches() {
        cranpose_services::SystemTheme::Dark
    } else {
        cranpose_services::SystemTheme::Light
    }
}

// Follows the system theme from now on. A change since the page read the
// theme arrives at once.
fn watch_system_theme(
    query: Option<web_sys::MediaQueryList>,
    platform_env: Rc<crate::platform_env::PlatformEnvironment>,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: &Rc<dyn Fn()>,
) -> Result<(), JsValue> {
    let Some(query) = query else {
        return Ok(());
    };
    let app = Rc::clone(app);
    let request_frame = Rc::clone(request_frame);
    let theme_source = query.clone();
    let follow = Rc::new(move || {
        if platform_env.set_system_theme(system_theme(&theme_source)) {
            app.borrow_mut().request_root_render();
            request_frame();
        }
    });
    let on_change = Rc::clone(&follow);
    let closure = Closure::wrap(Box::new(move || on_change()) as Box<dyn FnMut()>);
    query.add_event_listener_with_callback("change", closure.as_ref().unchecked_ref())?;
    closure.forget();
    follow();
    Ok(())
}

struct ReshapeContext {
    canvas: HtmlCanvasElement,
    window: web_sys::Window,
    app: Rc<RefCell<AppShell<WebRenderer>>>,
    platform: Rc<RefCell<WebPlatform>>,
    target: WebReshapeTarget,
    surface_dirty: Rc<Cell<bool>>,
    request_frame: Rc<dyn Fn()>,
    floating_size_owed: Rc<Cell<Option<(f32, f32)>>>,
    device_size: Rc<Cell<Option<(u32, u32)>>>,
}

fn make_reshape(ctx: ReshapeContext) -> ReshapeFn {
    let ReshapeContext {
        canvas,
        window,
        app,
        platform,
        target,
        surface_dirty,
        request_frame,
        floating_size_owed,
        device_size,
    } = ctx;
    Rc::new(move |requested: Option<(f32, f32)>| {
        if let Some(size) = requested {
            apply_requested_canvas_size(&canvas, &window, size, &floating_size_owed);
        }
        let host = canvas_window(&canvas, &window);
        let scale_factor = host.device_pixel_ratio();
        let (width, height) = canvas_css_size(&canvas);
        let (buffer_width, buffer_height) = super::surface_scale::web_canvas_device_size(
            width,
            height,
            scale_factor,
            device_size.get(),
        );
        let render_scale = super::surface_scale::web_canvas_buffer_scale(scale_factor);
        let unchanged = match &target {
            #[cfg(feature = "renderer-wgpu")]
            WebReshapeTarget::Wgpu { surface_config, .. } => {
                let config = surface_config.borrow();
                config.width == buffer_width && config.height == buffer_height
            }
            #[cfg(feature = "renderer-pixels")]
            WebReshapeTarget::Pixels(presenter) => {
                presenter.size() == (buffer_width, buffer_height)
            }
        };
        if unchanged && requested.is_none() {
            return;
        }
        {
            let mut app_mut = app.borrow_mut();
            match &target {
                #[cfg(feature = "renderer-wgpu")]
                WebReshapeTarget::Wgpu {
                    surface,
                    surface_config,
                } => {
                    let mut config = surface_config.borrow_mut();
                    config.width = buffer_width;
                    config.height = buffer_height;
                    if let Some(device) = app_mut.renderer().as_wgpu().and_then(|r| r.try_device())
                    {
                        surface.configure(device, &config);
                    }
                }
                #[cfg(feature = "renderer-pixels")]
                WebReshapeTarget::Pixels(presenter) => {
                    canvas.set_width(buffer_width);
                    canvas.set_height(buffer_height);
                    presenter.resize(buffer_width, buffer_height, render_scale as f32);
                }
            }
            app_mut.set_buffer_size(buffer_width, buffer_height);
            app_mut.set_viewport(width as f32, height as f32);
            app_mut.set_density(render_scale as f32);
            app_mut.request_root_render();
        }
        platform.borrow_mut().set_scale_factor(scale_factor);
        super::host_surface::publish(width as f32, height as f32, render_scale as f32);
        surface_dirty.set(true);
        request_frame();
    })
}

fn configure_web_app(
    app: &mut AppShell<WebRenderer>,
    window: &web_sys::Window,
    settings: &AppSettings,
) {
    app.set_semantics_enabled(settings.web_accessibility_on_start);
    if super::context_click::is_apple_host(window) {
        app.set_text_editing_platform(cranpose_ui::TextEditingPlatform::MacOs);
    }
    settings.developer_tools.install(app);
}

/// Runs a web Compose application with WebGPU, WebGL2, or CPU 2D canvas rendering.
///
/// Called by `AppLauncher::run_web()`. This is the framework-level
/// entrypoint that manages the web canvas and rendering.
///
/// **Note:** Applications should use `AppLauncher` instead of calling this directly.
pub async fn run(
    canvas_id: &str,
    settings: AppSettings,
    content: impl FnMut() + 'static,
) -> Result<(), JsValue> {
    console_error_panic_hook::set_once();

    let platform_env = crate::platform_env::PlatformEnvironment::new();
    let mut content = content;
    let content = {
        let env = Rc::clone(&platform_env);
        move || env.compose_root(&mut content)
    };

    super::services::register();
    super::host_surface::install();
    settings.start_process();

    let window = web_sys::window().ok_or("no global window exists")?;
    let document = window
        .document()
        .ok_or("should have a document on window")?;

    let mut canvas = document
        .get_element_by_id(canvas_id)
        .ok_or_else(|| format!("canvas with id '{canvas_id}' not found"))?
        .dyn_into::<HtmlCanvasElement>()?;

    let scale_factor = window.device_pixel_ratio();

    apply_canvas_inline_styles(&canvas, &settings)?;
    let (css_width, css_height) = canvas_css_size(&canvas);
    let width = css_width.round() as u32;
    let height = css_height.round() as u32;
    let render_scale = super::surface_scale::web_canvas_buffer_scale(scale_factor);
    let buffer_dims =
        super::surface_scale::web_canvas_device_size(css_width, css_height, scale_factor, None);
    let surface_dirty = Rc::new(Cell::new(true));

    let started = start_backend(
        &window,
        &mut canvas,
        &settings,
        CanvasMetrics {
            css: (width, height),
            buffer: buffer_dims,
            render_scale,
            scale_factor,
        },
        &surface_dirty,
    )
    .await?;
    // Register the canvas after backend startup: a GPU-to-CPU fallback replaces
    // the element in the DOM, and floating windows must follow the live canvas.
    super::frame_host::follow(&canvas);

    #[cfg(feature = "renderer-wgpu")]
    let gpu_slot = match &started {
        BackendStart::Wgpu(wgpu) => wgpu.device_loss.slot(),
        #[cfg(feature = "renderer-pixels")]
        BackendStart::Pixels { .. } => crate::gpu_context::GpuContextSlot::replaceable(None),
    };
    #[cfg(feature = "renderer-wgpu")]
    let content = crate::gpu_context::provide_gpu_context_slot(gpu_slot, content);

    let unpacked = unpack_started(started);

    // The page runs idle prefetch passes between frames (`IdleWork`): a lazy
    // list leaves them the items beyond its viewport that its scroll does
    // not soon reach.
    cranpose_ui::set_idle_prefetch_passes(true);
    // Read once the GPU started: the first frame then has the theme that the
    // person chose meanwhile.
    let theme_query = read_initial_system_theme(&window, &platform_env);
    let app = Rc::new(RefCell::new(AppShell::new_with_display_scale(
        unpacked.renderer,
        default_root_key(),
        content,
        (unpacked.actual_width, unpacked.actual_height),
        (css_width as f32, css_height as f32),
        initial_display_scale(&window, unpacked.effective_scale as f32),
    )));
    configure_web_app(&mut app.borrow_mut(), &window, &settings);
    let platform = Rc::new(RefCell::new(WebPlatform::default()));
    platform.borrow_mut().set_scale_factor(scale_factor);

    let render_loop: RenderLoop = Rc::new(RefCell::new(None));
    let frame_pending = Rc::new(Cell::new(false));
    let frame_timer = Rc::new(WebFrameTimer::default());
    let request_frame = make_request_frame(&frame_pending, &render_loop, &frame_timer);
    super::host_surface::wake_with(Rc::clone(&request_frame));
    let accessibility = initial_accessibility_bridge(
        settings.web_accessibility_on_start,
        &document,
        &canvas,
        &app,
        &request_frame,
    )?;
    let frame_running = Rc::new(Cell::new(false));
    app.borrow_mut().set_frame_waker(frame_waker(
        Rc::clone(&request_frame),
        Rc::clone(&frame_running),
        woken_task_pump(Rc::downgrade(&app)),
    ));

    let floating_size_owed: Rc<Cell<Option<(f32, f32)>>> = Rc::new(Cell::new(None));
    let device_size: Rc<Cell<Option<(u32, u32)>>> = Rc::new(Cell::new(None));
    let reshape = make_reshape(ReshapeContext {
        canvas: canvas.clone(),
        window: window.clone(),
        app: Rc::clone(&app),
        platform: Rc::clone(&platform),
        target: unpacked.reshape_target,
        surface_dirty: Rc::clone(&surface_dirty),
        request_frame: Rc::clone(&request_frame),
        floating_size_owed: Rc::clone(&floating_size_owed),
        device_size: Rc::clone(&device_size),
    });
    super::host_surface::publish(
        css_width as f32,
        css_height as f32,
        unpacked.effective_scale as f32,
    );
    let canvas_watch = start_canvas_watch(&canvas, &reshape, device_size);

    let initial_phase = Rc::new(Cell::new(InitialFramePhase::PendingPresent));
    let on_visible_outside_raf = outside_raf_present_hook(&initial_phase, &request_frame);
    let presenter = build_presenter(
        unpacked.presenter_handles,
        &window,
        &canvas,
        &app,
        &surface_dirty,
        &request_frame,
        &on_visible_outside_raf,
    )?;

    let deferred_setup = PostFirstPresentArgs {
        window: window.clone(),
        document: document.clone(),
        canvas: canvas.clone(),
        app: Rc::clone(&app),
        platform,
        platform_env: Rc::clone(&platform_env),
        theme_query,
        accessibility: Rc::clone(&accessibility),
        request_frame: Rc::clone(&request_frame),
        floating_size_owed,
    };

    let run_frame = install_frame_loop(FrameLoopArgs {
        document,
        canvas,
        app,
        presenter,
        reshape,
        canvas_watch,
        accessibility,
        frame_pending,
        frame_running,
        frame_timer,
        render_loop,
        request_frame,
        initial_phase,
        custom_cursor_size: settings.custom_cursor_size,
        #[cfg(feature = "webview")]
        platform_env,
    });
    // Frame 0 is already composed and laid out by `AppShell::new_with_display_scale`;
    // draw and present it immediately rather than waiting an extra rAF tick.
    run_frame(FrameInvocation::Startup);

    // Defer non-Frame-0 listeners (input, clipboard, drop, battery, lifecycle,
    // media-query watchers, and inactive accessibility bridge) until after Frame 0
    // returns so V8 Liftoff skips compiling them before the first visible frame.
    schedule_post_first_present(&window, deferred_setup);

    Ok(())
}

fn initial_accessibility_bridge(
    install_on_start: bool,
    document: &web_sys::Document,
    canvas: &HtmlCanvasElement,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: &Rc<dyn Fn()>,
) -> Result<Rc<RefCell<Option<super::accessibility::WebAccessibilityBridge>>>, JsValue> {
    let bridge = if install_on_start {
        let installed = super::accessibility::WebAccessibilityBridge::install(
            document,
            canvas.clone(),
            Rc::clone(app),
            Rc::clone(request_frame),
        )?;
        app.borrow_mut()
            .set_platform_text_input(installed.text_input_handler());
        Some(installed)
    } else {
        None
    };
    Ok(Rc::new(RefCell::new(bridge)))
}

fn start_canvas_watch(
    canvas: &HtmlCanvasElement,
    reshape: &ReshapeFn,
    device_size: Rc<Cell<Option<(u32, u32)>>>,
) -> Rc<super::canvas_watch::CanvasWatch> {
    let reshape = Rc::clone(reshape);
    let watch = Rc::new(super::canvas_watch::CanvasWatch::new(
        canvas.clone(),
        Rc::new(move || reshape(None)),
        device_size,
    ));
    watch.follow();
    watch
}

struct PostFirstPresentArgs {
    window: web_sys::Window,
    document: web_sys::Document,
    canvas: HtmlCanvasElement,
    app: Rc<RefCell<AppShell<WebRenderer>>>,
    platform: Rc<RefCell<WebPlatform>>,
    platform_env: Rc<crate::platform_env::PlatformEnvironment>,
    theme_query: Option<web_sys::MediaQueryList>,
    accessibility: Rc<RefCell<Option<super::accessibility::WebAccessibilityBridge>>>,
    request_frame: Rc<dyn Fn()>,
    floating_size_owed: Rc<Cell<Option<(f32, f32)>>>,
}

fn schedule_post_first_present(window: &web_sys::Window, args: PostFirstPresentArgs) {
    let callback = Closure::once_into_js(move || {
        install_post_first_present(args);
    });
    if window
        .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), 0)
        .is_err()
    {
        log::error!("failed to schedule post-first-present web listeners");
    }
}

#[inline(never)]
fn install_post_first_present(args: PostFirstPresentArgs) {
    let PostFirstPresentArgs {
        window,
        document,
        canvas,
        app,
        platform,
        platform_env,
        theme_query,
        accessibility,
        request_frame,
        floating_size_owed,
    } = args;
    if let Err(error) = watch_system_theme(theme_query, platform_env, &app, &request_frame) {
        log::error!("web system theme listener install failed: {error:?}");
    }
    if accessibility.borrow().is_none() {
        match super::accessibility::WebAccessibilityBridge::install(
            &document,
            canvas.clone(),
            Rc::clone(&app),
            Rc::clone(&request_frame),
        ) {
            Ok(bridge) => {
                app.borrow_mut()
                    .set_platform_text_input(bridge.text_input_handler());
                *accessibility.borrow_mut() = Some(bridge);
                sync_accessibility_bridge(&accessibility, &document, &app);
            }
            Err(error) => log::error!("web accessibility install failed: {error:?}"),
        }
    }
    super::clipboard::install(&app, Rc::clone(&request_frame));
    if let Err(error) = super::drop::install(&canvas, Rc::clone(&app), Rc::clone(&request_frame)) {
        log::error!("web drop listener install failed: {error:?}");
    }
    super::power::start_battery_probe(Rc::clone(&request_frame));
    super::accessibility_options::watch(&window, Rc::clone(&app), Rc::clone(&request_frame));
    super::lifecycle::watch(&window, Rc::clone(&request_frame));
    if let Err(error) =
        super::dom_listeners::attach(&document, &canvas, &app, &platform, &request_frame)
    {
        log::error!("web DOM listener install failed: {error:?}");
    }
    if let Err(error) = resize_owed_on_release(&canvas, &window, floating_size_owed) {
        log::error!("web floating resize listener install failed: {error:?}");
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InitialFramePhase {
    PendingPresent,
    AwaitingCommit,
    Running,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameInvocation {
    Startup,
    AnimationFrame,
}

struct FrameLoopArgs {
    document: web_sys::Document,
    canvas: HtmlCanvasElement,
    app: Rc<RefCell<AppShell<WebRenderer>>>,
    presenter: super::backend_host::WebPresenter,
    reshape: ReshapeFn,
    canvas_watch: Rc<super::canvas_watch::CanvasWatch>,
    accessibility: Rc<RefCell<Option<super::accessibility::WebAccessibilityBridge>>>,
    frame_pending: Rc<Cell<bool>>,
    frame_running: Rc<Cell<bool>>,
    frame_timer: Rc<WebFrameTimer>,
    render_loop: RenderLoop,
    request_frame: Rc<dyn Fn()>,
    initial_phase: Rc<Cell<InitialFramePhase>>,
    custom_cursor_size: crate::app_launcher::CustomCursorSize,
    #[cfg(feature = "webview")]
    platform_env: Rc<crate::platform_env::PlatformEnvironment>,
}

fn install_frame_loop(args: FrameLoopArgs) -> Rc<dyn Fn(FrameInvocation)> {
    let FrameLoopArgs {
        document,
        canvas,
        app,
        presenter,
        reshape,
        canvas_watch,
        accessibility,
        frame_pending,
        frame_running,
        frame_timer,
        render_loop,
        request_frame,
        initial_phase,
        custom_cursor_size,
        #[cfg(feature = "webview")]
        platform_env,
    } = args;
    let render_loop_for_deadline = Rc::clone(&render_loop);
    let frame_guard = (Rc::clone(&app), Rc::clone(&frame_pending));
    #[cfg(feature = "webview")]
    let request_frame_for_loop = Rc::clone(&request_frame);
    let cursors = RefCell::new(super::cursor::WebCursors::new(&canvas, custom_cursor_size));
    #[cfg(feature = "webview")]
    let webviews = RefCell::new(super::webview::BrowserViews::default());
    #[cfg(feature = "webview")]
    let webview_canvas = canvas.clone();
    let idle_work = super::idle_work::IdleWork::new(&app, &frame_pending, &request_frame);

    let run_frame: Rc<dyn Fn(FrameInvocation)> = Rc::new(move |invocation| {
        let frame_started_at = web_time::Instant::now();
        frame_pending.set(false);
        if initial_phase.get() == InitialFramePhase::AwaitingCommit {
            // Frame 0 drew outside rAF (synchronously during startup or via
            // async pipeline landing); let this BeginMainFrame commit that
            // backbuffer before Frame 1 recomposes and overwrites the canvas.
            initial_phase.set(InitialFramePhase::Running);
            let frame_driver = WebPlatformFrameDriver {
                frame_timer: &frame_timer,
                frame_pending: &frame_pending,
                render_loop: &render_loop_for_deadline,
            };
            let schedule = schedule_next_frame(&app, &accessibility, &frame_driver);
            idle_work.queue_after_frame(frame_started_at, schedule);
            return;
        }
        frame_running.set(true);
        canvas_watch.follow();
        #[cfg(feature = "webview")]
        webviews.borrow_mut().dispatch(&platform_env.native_views);
        let settling_initial = initial_phase.get() == InitialFramePhase::PendingPresent;
        let update_result = if settling_initial {
            app.borrow_mut().settle_initial_frame()
        } else {
            app.borrow_mut().update()
        };
        #[cfg(feature = "webview")]
        webviews.borrow_mut().sync(
            &platform_env.native_views,
            &mut app.borrow_mut(),
            &webview_canvas,
            &request_frame_for_loop,
        );
        // A size the app asked for in this update is applied in the same
        // frame, while the gesture that led to it still counts as one: a
        // floating window only resizes itself in answer to one.
        if let Some(size) = super::host_surface::take_requested_size() {
            reshape(Some(size));
            app.borrow_mut().update_without_frame();
        }
        if let Some(icon) = app.borrow().take_pointer_icon_change() {
            sync_pointer_icon_change(&cursors, &document, &canvas, icon);
        }
        if accessibility.borrow().is_some() {
            sync_accessibility_bridge(&accessibility, &document, &app);
        }

        let presented = presenter.present_if_needed(&app, update_result, frame_started_at);

        frame_running.set(false);
        let frame_driver = WebPlatformFrameDriver {
            frame_timer: &frame_timer,
            frame_pending: &frame_pending,
            render_loop: &render_loop_for_deadline,
        };
        let schedule = schedule_next_frame(&app, &accessibility, &frame_driver);
        if settling_initial && presented == WebFramePresent::Visible {
            if invocation == FrameInvocation::Startup {
                initial_phase.set(InitialFramePhase::AwaitingCommit);
                if !frame_pending.get() {
                    request_frame();
                }
            } else {
                initial_phase.set(InitialFramePhase::Running);
                idle_work.queue_after_frame(frame_started_at, schedule);
            }
        } else {
            idle_work.queue_after_frame(frame_started_at, schedule);
        }
    });

    run_on_animation_frames(&run_frame, &render_loop, frame_guard);
    run_frame
}

/// Runs `run_frame` in each animation frame of the browser.
///
/// WebKit runs animation frames while `window.open` waits for the new window.
/// The click that opens the window still holds the app then. Such a frame draws
/// nothing and asks for the next one.
fn run_on_animation_frames(
    run_frame: &Rc<dyn Fn(FrameInvocation)>,
    render_loop: &RenderLoop,
    (app, frame_pending): (Rc<RefCell<AppShell<WebRenderer>>>, Rc<Cell<bool>>),
) {
    let run_frame = Rc::clone(run_frame);
    let next = Rc::clone(render_loop);
    *render_loop.borrow_mut() = Some(Closure::wrap(Box::new(move || {
        if app.try_borrow_mut().is_ok() {
            run_frame(FrameInvocation::AnimationFrame);
        } else {
            frame_pending.set(false);
            request_web_frame(&frame_pending, &next, None);
        }
    }) as Box<dyn FnMut()>));
}

#[inline(never)]
fn sync_pointer_icon_change(
    cursors: &RefCell<super::cursor::WebCursors>,
    document: &web_sys::Document,
    canvas: &HtmlCanvasElement,
    icon: cranpose_ui_graphics::PointerIcon,
) {
    super::cursor::sync_pointer_icon(cursors, document, canvas, Some(icon));
}

#[inline(never)]
fn sync_accessibility_bridge(
    accessibility: &RefCell<Option<super::accessibility::WebAccessibilityBridge>>,
    document: &web_sys::Document,
    app: &RefCell<AppShell<WebRenderer>>,
) {
    if let Ok(mut app_mut) = app.try_borrow_mut()
        && let Some(bridge) = accessibility.borrow_mut().as_mut()
        && let Err(error) = bridge.sync(document, &mut app_mut)
    {
        log::error!("web accessibility sync failed: {error:?}");
    }
}

fn make_request_frame(
    frame_pending: &Rc<Cell<bool>>,
    render_loop: &RenderLoop,
    frame_timer: &Rc<WebFrameTimer>,
) -> Rc<dyn Fn()> {
    let frame_pending = Rc::clone(frame_pending);
    let render_loop = Rc::clone(render_loop);
    let frame_timer = Rc::clone(frame_timer);
    Rc::new(move || request_web_frame(&frame_pending, &render_loop, Some(&frame_timer)))
}

fn outside_raf_present_hook(
    initial_phase: &Rc<Cell<InitialFramePhase>>,
    request_frame: &Rc<dyn Fn()>,
) -> Rc<dyn Fn()> {
    let initial_phase = Rc::clone(initial_phase);
    let request_frame = Rc::clone(request_frame);
    Rc::new(move || {
        if initial_phase.get() == InitialFramePhase::PendingPresent {
            initial_phase.set(InitialFramePhase::AwaitingCommit);
            request_frame();
        }
    })
}

fn schedule_next_frame(
    app: &RefCell<AppShell<WebRenderer>>,
    accessibility: &RefCell<Option<super::accessibility::WebAccessibilityBridge>>,
    frame_driver: &WebPlatformFrameDriver<'_>,
) -> FrameSchedule {
    let schedule = app.borrow().schedule_platform_frame(frame_driver);
    if schedule.is_idle() {
        release_kept_copy_when_idle(app);
    }
    if accessibility.borrow().is_some() {
        wake_for_accessibility(accessibility, frame_driver, schedule);
    }
    schedule
}

#[inline(never)]
fn wake_for_accessibility(
    accessibility: &RefCell<Option<super::accessibility::WebAccessibilityBridge>>,
    frame_driver: &WebPlatformFrameDriver<'_>,
    schedule: FrameSchedule,
) {
    let wake = accessibility
        .borrow()
        .as_ref()
        .and_then(super::accessibility::WebAccessibilityBridge::sync_wake);
    frame_driver.also_wake_at(schedule, wake);
}

// Once the app holds still, the copy of the frame the renderer may keep for
// the canvas goes until frames change again.
#[inline(never)]
fn release_kept_copy_when_idle(app: &RefCell<AppShell<WebRenderer>>) {
    app.borrow_mut().renderer().release_kept_copy();
}

fn frame_waker(
    request_frame: Rc<dyn Fn()>,
    frame_running: Rc<Cell<bool>>,
    run_tasks: impl Fn() + 'static,
) -> impl Fn() + 'static {
    move || {
        if !frame_running.get() {
            request_frame();
        }
        run_tasks();
    }
}

fn woken_task_pump(app: std::rc::Weak<RefCell<AppShell<WebRenderer>>>) -> impl Fn() + 'static {
    let queued = Rc::new(Cell::new(false));
    move || {
        if queued.replace(true) {
            return;
        }
        let queued = Rc::clone(&queued);
        let app = std::rc::Weak::clone(&app);
        super::task::spawn(async move {
            queued.set(false);
            if let Some(app) = app.upgrade()
                && let Ok(mut app) = app.try_borrow_mut()
            {
                app.run_pending_tasks();
            }
        });
    }
}

fn request_web_frame(
    frame_pending: &Cell<bool>,
    render_loop: &RenderLoop,
    timer: Option<&WebFrameTimer>,
) {
    if let Some(timer) = timer {
        timer.pending.set(false);
        timer
            .generation
            .set(timer.generation.get().saturating_add(1));
    }
    let Some(host) = super::frame_host::window() else {
        log::error!("requestAnimationFrame unavailable: browser window is not available");
        return;
    };
    if frame_pending.replace(true) && super::frame_host::asked_of(&host) {
        return;
    }
    let render_loop = render_loop.borrow();
    let Some(render_loop) = render_loop.as_ref() else {
        frame_pending.set(false);
        return;
    };
    if super::frame_host::request_frame(&host, render_loop) {
        super::frame_host::note_asked(&host);
    } else {
        frame_pending.set(false);
    }
}

fn request_web_frame_at_deadline(
    timer: &Rc<WebFrameTimer>,
    deadline: web_time::Instant,
    frame_pending: &Rc<Cell<bool>>,
    render_loop: &RenderLoop,
) {
    if frame_pending.get() || timer.pending.get() {
        return;
    }
    timer.pending.set(true);
    let generation = timer.generation.get();
    let delay = deadline
        .checked_duration_since(web_time::Instant::now())
        .unwrap_or_default();
    let delay_ms = delay.as_millis().min(i32::MAX as u128) as i32;
    let timer_for_timeout = Rc::clone(timer);
    let frame_pending_for_timeout = Rc::clone(frame_pending);
    let render_loop_for_timeout = Rc::clone(render_loop);
    let callback = Closure::once_into_js(move || {
        if timer_for_timeout.generation.get() != generation {
            return;
        }
        timer_for_timeout.pending.set(false);
        request_web_frame(
            &frame_pending_for_timeout,
            &render_loop_for_timeout,
            Some(&timer_for_timeout),
        );
    });
    let Some(window) = super::frame_host::window() else {
        log::error!("setTimeout unavailable: browser window is not available");
        timer.pending.set(false);
        request_web_frame(frame_pending, render_loop, Some(timer));
        return;
    };
    if let Err(error) = window
        .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), delay_ms)
    {
        log::error!("setTimeout registration failed for frame deadline: {error:?}");
        timer.pending.set(false);
        request_web_frame(frame_pending, render_loop, Some(timer));
    }
}

fn clear_web_frame_wake(timer: &WebFrameTimer) {
    timer.pending.set(false);
    timer
        .generation
        .set(timer.generation.get().saturating_add(1));
}
