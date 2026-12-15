use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{AppShell, FrameSchedule, PlatformFrameDriver, default_root_key};
use cranpose_platform_web::WebPlatform;
use wasm_bindgen::{JsCast, prelude::*};
use web_sys::{HtmlCanvasElement, PointerEvent, WheelEvent};

#[cfg(feature = "renderer-wgpu")]
use super::backend_host::BackendStart;
use super::{
    accessibility_options::initial_display_scale,
    backend_host::{
        CanvasMetrics, WebReshapeTarget, build_presenter, start_backend, unpack_started,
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

fn wheel_uptime_millis() -> u64 {
    crate::thread_state::with(|state| {
        state
            .web
            .wheel_epoch
            .get_or_init(web_time::Instant::now)
            .elapsed()
            .as_millis() as u64
    })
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

fn attach_dom_listeners(
    document: &web_sys::Document,
    canvas: &HtmlCanvasElement,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    platform: &Rc<RefCell<WebPlatform>>,
    request_frame: &Rc<dyn Fn()>,
) -> Result<(), JsValue> {
    {
        let app = Rc::clone(app);
        let platform = Rc::clone(platform);
        let wheel_canvas = canvas.clone();
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: WheelEvent| {
            let (x, y) = super::pointer::canvas_position(&wheel_canvas, &event);
            let logical = platform.borrow().pointer_position(x, y);
            let wheel = super::wheel::wheel_scroll_from_dom(
                event.delta_x() as f32,
                event.delta_y() as f32,
                event.delta_mode(),
                super::wheel::WebWheelPage {
                    width: wheel_canvas.client_width() as f32,
                    height: wheel_canvas.client_height() as f32,
                },
                web_modifiers(&event),
                wheel_uptime_millis(),
            );
            if let Ok(mut app_mut) = app.try_borrow_mut() {
                if app_mut.wheel_scrolled_at(logical.x, logical.y, wheel) {
                    event.prevent_default();
                }
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        canvas.add_event_listener_with_callback("wheel", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }

    super::pointer::listen(
        canvas,
        Rc::clone(app),
        Rc::clone(platform),
        Rc::clone(request_frame),
    )?;

    attach_keyboard_listeners(document, app, request_frame)?;
    attach_clipboard_listeners(document, app, request_frame)
}

fn attach_keyboard_listeners(
    document: &web_sys::Document,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: &Rc<dyn Fn()>,
) -> Result<(), JsValue> {
    {
        let app = Rc::clone(app);
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::KeyboardEvent| {
            use cranpose_app_shell::{KeyEvent, KeyEventType};
            let Some((key, modifiers)) = super::keys::web_key_event_prefix(&event) else {
                return;
            };
            let text = {
                let key = event.key();
                if key.len() == 1 { key } else { String::new() }
            };
            let key_event = KeyEvent::new(key, text, modifiers, KeyEventType::KeyDown)
                .with_repeat_count(u32::from(event.repeat()));
            if let Ok(mut app_mut) = app.try_borrow_mut() {
                if super::keys::key_down_taken(&mut app_mut, &key_event) {
                    event.prevent_default();
                }
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        document.add_event_listener_with_callback("keydown", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
    {
        let app = Rc::clone(app);
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::KeyboardEvent| {
            use cranpose_app_shell::{KeyEvent, KeyEventType};
            let Some((key, modifiers)) = super::keys::web_key_event_prefix(&event) else {
                return;
            };
            let key_event = KeyEvent::new(key, "", modifiers, KeyEventType::KeyUp);
            if let Ok(mut app_mut) = app.try_borrow_mut() {
                app_mut.on_key_event(&key_event);
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        document.add_event_listener_with_callback("keyup", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
    Ok(())
}

fn attach_clipboard_listeners(
    document: &web_sys::Document,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: &Rc<dyn Fn()>,
) -> Result<(), JsValue> {
    {
        let app = Rc::clone(app);
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::ClipboardEvent| {
            if let Some(data) = event.clipboard_data()
                && let Ok(text) = data.get_data("text/plain")
                && !text.is_empty()
                && let Ok(mut app_mut) = app.try_borrow_mut()
            {
                if app_mut.on_paste(&text) {
                    event.prevent_default();
                }
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        document.add_event_listener_with_callback("paste", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
    {
        let app = Rc::clone(app);
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::ClipboardEvent| {
            if let Ok(mut app_mut) = app.try_borrow_mut()
                && let Some(text) = app_mut.on_copy()
            {
                if let Some(data) = event.clipboard_data() {
                    let _ = data.set_data("text/plain", &text);
                    event.prevent_default();
                }
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        document.add_event_listener_with_callback("copy", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
    {
        let app = Rc::clone(app);
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::ClipboardEvent| {
            if let Ok(mut app_mut) = app.try_borrow_mut()
                && let Some(text) = app_mut.on_cut()
            {
                if let Some(data) = event.clipboard_data() {
                    let _ = data.set_data("text/plain", &text);
                    event.prevent_default();
                }
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        document.add_event_listener_with_callback("cut", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
    Ok(())
}

fn watch_system_theme(
    window: &web_sys::Window,
    platform_env: &Rc<crate::platform_env::PlatformEnvironment>,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: &Rc<dyn Fn()>,
) -> Result<(), JsValue> {
    if let Ok(Some(query)) = window.match_media("(prefers-color-scheme: dark)") {
        let initial = if query.matches() {
            cranpose_services::SystemTheme::Dark
        } else {
            cranpose_services::SystemTheme::Light
        };
        platform_env.set_system_theme(initial);
        let env = Rc::clone(platform_env);
        let app_for_theme = Rc::clone(app);
        let request_frame_for_theme = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::MediaQueryListEvent| {
            let theme = if event.matches() {
                cranpose_services::SystemTheme::Dark
            } else {
                cranpose_services::SystemTheme::Light
            };
            if env.set_system_theme(theme) {
                app_for_theme.borrow_mut().request_root_render();
                request_frame_for_theme();
            }
        }) as Box<dyn FnMut(_)>);
        query.add_event_listener_with_callback("change", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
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
        canvas.set_width(buffer_width);
        canvas.set_height(buffer_height);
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

    if let Some(html_element) = canvas.dyn_ref::<web_sys::HtmlElement>() {
        let style = html_element.style();
        for (property, value) in
            super::canvas_layout::canvas_inline_styles(settings.web_fill_viewport)
        {
            style.set_property(property, value)?;
        }
    }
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
    let app = Rc::new(RefCell::new(AppShell::new_with_display_scale(
        unpacked.renderer,
        default_root_key(),
        content,
        (unpacked.actual_width, unpacked.actual_height),
        (css_width as f32, css_height as f32),
        initial_display_scale(&window, unpacked.effective_scale as f32),
    )));
    app.borrow_mut()
        .set_semantics_enabled(settings.web_accessibility_on_start);
    app.borrow_mut().set_dev_options(settings.dev_options);
    crate::accessibility::install_inspector(&mut app.borrow_mut(), settings.developer_inspector);
    let platform = Rc::new(RefCell::new(WebPlatform::default()));
    platform.borrow_mut().set_scale_factor(scale_factor);

    let render_loop: RenderLoop = Rc::new(RefCell::new(None));
    let frame_pending = Rc::new(Cell::new(false));
    let frame_timer = Rc::new(WebFrameTimer::default());
    let request_frame: Rc<dyn Fn()> = {
        let frame_pending = Rc::clone(&frame_pending);
        let render_loop = Rc::clone(&render_loop);
        let frame_timer = Rc::clone(&frame_timer);
        Rc::new(move || request_web_frame(&frame_pending, &render_loop, Some(&frame_timer)))
    };
    super::host_surface::wake_with(Rc::clone(&request_frame));
    let accessibility = Rc::new(RefCell::new(
        super::accessibility::WebAccessibilityBridge::install(
            &document,
            canvas.clone(),
            Rc::clone(&app),
            Rc::clone(&request_frame),
        )?,
    ));
    let frame_running = Rc::new(Cell::new(false));
    app.borrow_mut().set_frame_waker(frame_waker(
        Rc::clone(&request_frame),
        Rc::clone(&frame_running),
        woken_task_pump(Rc::downgrade(&app)),
    ));
    super::clipboard::install(&app, Rc::clone(&request_frame));
    super::drop::install(&canvas, Rc::clone(&request_frame))?;
    super::power::start_battery_probe(Rc::clone(&request_frame));
    app.borrow_mut()
        .set_platform_text_input(accessibility.borrow().text_input_handler());
    watch_system_theme(&window, &platform_env, &app, &request_frame)?;
    super::accessibility_options::watch(&window, Rc::clone(&app), Rc::clone(&request_frame));
    super::lifecycle::watch(&window, Rc::clone(&request_frame));
    attach_dom_listeners(&document, &canvas, &app, &platform, &request_frame)?;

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
    resize_owed_on_release(&canvas, &window, floating_size_owed)?;
    let canvas_watch = Rc::new(super::canvas_watch::CanvasWatch::new(
        canvas.clone(),
        {
            let reshape = Rc::clone(&reshape);
            Rc::new(move || reshape(None))
        },
        device_size,
    ));
    canvas_watch.follow();

    let presenter = build_presenter(
        unpacked.presenter_handles,
        &window,
        &canvas,
        &app,
        &surface_dirty,
        &request_frame,
    )?;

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
        custom_cursor_size: settings.custom_cursor_size,
        #[cfg(feature = "webview")]
        platform_env,
    });
    // Frame 0 is already composed and laid out by `AppShell::new_with_display_scale`;
    // draw and present it immediately rather than waiting an extra rAF tick.
    run_frame();

    Ok(())
}

struct FrameLoopArgs {
    document: web_sys::Document,
    canvas: HtmlCanvasElement,
    app: Rc<RefCell<AppShell<WebRenderer>>>,
    presenter: super::backend_host::WebPresenter,
    reshape: ReshapeFn,
    canvas_watch: Rc<super::canvas_watch::CanvasWatch>,
    accessibility: Rc<RefCell<super::accessibility::WebAccessibilityBridge>>,
    frame_pending: Rc<Cell<bool>>,
    frame_running: Rc<Cell<bool>>,
    frame_timer: Rc<WebFrameTimer>,
    render_loop: RenderLoop,
    request_frame: Rc<dyn Fn()>,
    custom_cursor_size: crate::app_launcher::CustomCursorSize,
    #[cfg(feature = "webview")]
    platform_env: Rc<crate::platform_env::PlatformEnvironment>,
}

fn install_frame_loop(args: FrameLoopArgs) -> Rc<dyn Fn()> {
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
        custom_cursor_size,
        #[cfg(feature = "webview")]
        platform_env,
    } = args;
    let render_loop_for_deadline = Rc::clone(&render_loop);
    #[cfg(feature = "webview")]
    let request_frame_for_loop = Rc::clone(&request_frame);
    let cursors = RefCell::new(super::cursor::WebCursors::new(&canvas, custom_cursor_size));
    #[cfg(feature = "webview")]
    let webviews = RefCell::new(super::webview::BrowserViews::default());
    #[cfg(feature = "webview")]
    let webview_canvas = canvas.clone();
    let idle_work = super::idle_work::IdleWork::new(&app, &frame_pending, &request_frame);

    let run_frame: Rc<dyn Fn()> = Rc::new(move || {
        let frame_started_at = web_time::Instant::now();
        frame_pending.set(false);
        frame_running.set(true);
        canvas_watch.follow();
        #[cfg(feature = "webview")]
        webviews.borrow_mut().dispatch(&platform_env.native_views);
        let update_result = app.borrow_mut().update();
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
        }
        super::cursor::sync_pointer_icon(
            &cursors,
            &document,
            &canvas,
            app.borrow().take_pointer_icon_change(),
        );
        if let Ok(mut app_mut) = app.try_borrow_mut()
            && let Err(error) = accessibility.borrow_mut().sync(&document, &mut app_mut)
        {
            log::error!("web accessibility sync failed: {error:?}");
        }

        presenter.present_if_needed(&app, update_result, frame_started_at);

        frame_running.set(false);
        let frame_driver = WebPlatformFrameDriver {
            frame_timer: &frame_timer,
            frame_pending: &frame_pending,
            render_loop: &render_loop_for_deadline,
        };
        let schedule = app.borrow().schedule_platform_frame(&frame_driver);
        release_kept_copy_when_idle(&app, schedule);
        frame_driver.also_wake_at(schedule, accessibility.borrow().sync_wake());
        idle_work.queue_after_frame(frame_started_at, schedule);
    });

    {
        let run_frame = Rc::clone(&run_frame);
        *render_loop.borrow_mut() = Some(Closure::wrap(Box::new(move || {
            run_frame();
        }) as Box<dyn FnMut()>));
    }
    run_frame
}

// Once the app holds still, the copy of the frame the renderer may keep for
// the canvas goes until frames change again.
fn release_kept_copy_when_idle(app: &RefCell<AppShell<WebRenderer>>, schedule: FrameSchedule) {
    if schedule.is_idle() {
        app.borrow_mut().renderer().release_kept_copy();
    }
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
        wasm_bindgen_futures::spawn_local(async move {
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
