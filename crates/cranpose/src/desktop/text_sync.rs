// Desktop IME state synchronization, native text context menus, and macOS
// Edit menu command dispatch for the winit event loop.

use std::{rc::Rc, sync::Arc, time::Instant};

use cranpose_app_shell::{AppShell, RootId, SurfaceMut};
use cranpose_core::NodeId;
use cranpose_platform_desktop_winit::DesktopWinitPlatform;
use cranpose_render_wgpu::WgpuRenderer;
use winit::{
    event::{ButtonSource, ElementState, MouseScrollDelta, WindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::ModifiersState,
    window::Window,
};

use super::{
    App, NativeWindowSurface, apply_primary_pointer_button_frame_request, input_frame_request,
    native_surface, request_redraw_once,
};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::desktop::text_edit_menu::{DesktopTextMenuBridge, drain_pending_text_menu};
use crate::desktop::{
    input::dispatch_keyboard_input,
    text_edit_menu::dispatch_other_mouse_button,
    text_input::{
        DesktopImeTracker, DesktopTextInput, WindowScale, dispatch_ime_event, sync_surface_ime,
    },
    x11_window_client::NativeWindowPlatformProbe,
};

// The input method and the edit menu of the main window, once it stands.
#[derive(Default)]
pub(super) struct PrimaryText {
    pub(super) ime: Option<Rc<DesktopImeTracker>>,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(super) menu: Option<DesktopTextMenuBridge>,
}

pub(super) struct SurfaceTextContext<'a> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(super) window: &'a dyn Window,
    pub(super) cursor_position: Option<(f32, f32)>,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(super) text_menu: Option<&'a DesktopTextMenuBridge>,
    pub(super) ime: Option<&'a DesktopImeTracker>,
}

pub(super) fn install_native_ime(
    app: &mut AppShell<WgpuRenderer>,
    root_id: NodeId,
    window: &Arc<dyn Window>,
) -> Rc<DesktopImeTracker> {
    if let Some(mut surface) = app.surface(RootId::Window(root_id)) {
        DesktopTextInput::install(&mut surface, window)
    } else {
        Rc::new(DesktopImeTracker::default())
    }
}

pub(super) fn note_ime_window_event(tracker: Option<&DesktopImeTracker>, event: &WindowEvent) {
    let Some(tracker) = tracker else {
        return;
    };
    if matches!(
        event,
        WindowEvent::SurfaceResized(_)
            | WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::Focused(true)
            | WindowEvent::Ime(_)
            | WindowEvent::PointerButton {
                state: ElementState::Released,
                ..
            }
    ) {
        tracker.mark_dirty();
    }
}

pub(super) fn handle_surface_keyboard_input(
    surface: &mut SurfaceMut<'_, WgpuRenderer>,
    current_modifiers: ModifiersState,
    event: winit::event::KeyEvent,
    context: &SurfaceTextContext<'_>,
) -> bool {
    let before = surface.text_selection_stamp();
    let mut changed = dispatch_keyboard_input(surface, current_modifiers, event);
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if drain_pending_text_menu(surface, context.window, context.text_menu) {
        changed = true;
    }
    if surface.text_selection_stamp() != before {
        surface.sync_selection_to_primary();
    }
    if let Some(tracker) = context.ime {
        tracker.mark_dirty();
    }
    changed
}

pub(super) fn handle_surface_other_mouse_button(
    surface: &mut SurfaceMut<'_, WgpuRenderer>,
    button_state: (&ButtonSource, ElementState),
    context: &SurfaceTextContext<'_>,
) -> bool {
    let mut handled = dispatch_other_mouse_button(surface, button_state, context.cursor_position);
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if drain_pending_text_menu(surface, context.window, context.text_menu) {
        handled = true;
    }
    if let Some(tracker) = context.ime {
        tracker.mark_dirty();
    }
    handled
}

pub(super) fn on_native_other_mouse_button(
    probe: &NativeWindowPlatformProbe,
    app: &mut AppShell<WgpuRenderer>,
    native: &mut NativeWindowSurface,
    button_state: (&ButtonSource, ElementState),
    #[cfg(any(target_os = "macos", target_os = "windows"))] text_menu: Option<
        &DesktopTextMenuBridge,
    >,
) {
    App::refresh_native_cursor_from_platform_pointer(probe, app, native);
    if let Some(mut surface) = native_surface(app, native) {
        let context = SurfaceTextContext {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            window: native.window.as_ref(),
            cursor_position: native.last_cursor_position,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            text_menu,
            ime: Some(&native.ime),
        };
        if handle_surface_other_mouse_button(&mut surface, button_state, &context) {
            native.last_frame_start_time = None;
            native.window.request_redraw();
        }
    }
}

pub(super) struct PrimarySurfaceEventContext<'a> {
    pub(super) window: &'a Arc<dyn Window>,
    pub(super) platform: &'a DesktopWinitPlatform,
    pub(super) probe: &'a NativeWindowPlatformProbe,
    pub(super) current_modifiers: ModifiersState,
    pub(super) last_cursor_position: &'a mut Option<(f32, f32)>,
    pub(super) last_frame_start_time: &'a mut Option<Instant>,
    pub(super) redraw_pending: &'a mut bool,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(super) text_menu: Option<&'a DesktopTextMenuBridge>,
    pub(super) ime: Option<&'a DesktopImeTracker>,
}

pub(super) fn deliver_primary_surface_event(
    app: &mut AppShell<WgpuRenderer>,
    ctx: &mut PrimarySurfaceEventContext<'_>,
    event: WindowEvent,
) -> Option<WindowEvent> {
    note_ime_window_event(ctx.ime, &event);
    match event {
        WindowEvent::PointerButton { state, button, .. }
            if !crate::winit_pointer::is_primary_pointer_button(&button) =>
        {
            App::refresh_primary_cursor_from_platform_pointer(
                ctx.probe,
                ctx.window,
                ctx.platform,
                app,
                ctx.last_cursor_position,
            );
            let context = SurfaceTextContext {
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                window: ctx.window.as_ref(),
                cursor_position: *ctx.last_cursor_position,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                text_menu: ctx.text_menu,
                ime: ctx.ime,
            };
            if handle_surface_other_mouse_button(&mut app.primary(), (&button, state), &context) {
                apply_primary_pointer_button_frame_request(
                    ctx.window,
                    ctx.last_frame_start_time,
                    ctx.redraw_pending,
                    input_frame_request(true),
                );
            }
            None
        }
        WindowEvent::KeyboardInput { event, .. } => {
            let context = SurfaceTextContext {
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                window: ctx.window.as_ref(),
                cursor_position: *ctx.last_cursor_position,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                text_menu: ctx.text_menu,
                ime: ctx.ime,
            };
            if handle_surface_keyboard_input(
                &mut app.primary(),
                ctx.current_modifiers,
                event,
                &context,
            ) {
                request_redraw_once(ctx.window, ctx.redraw_pending);
            }
            None
        }
        WindowEvent::Ime(ime_event) => {
            dispatch_ime_event(&mut app.primary(), ime_event);
            None
        }
        other => Some(other),
    }
}

pub(super) fn dispatch_mouse_wheel(
    surface: &mut SurfaceMut<'_, WgpuRenderer>,
    platform: &DesktopWinitPlatform,
    current_modifiers: ModifiersState,
    cursor_position: Option<(f32, f32)>,
    delta: MouseScrollDelta,
) -> bool {
    platform.scroll_delta(delta).is_some_and(|logical_delta| {
        let wheel = crate::winit_wheel::wheel_scroll_from_winit(
            logical_delta,
            current_modifiers,
            wheel_uptime_millis(),
        );
        match cursor_position {
            Some((x, y)) => surface.wheel_scrolled_at(x, y, wheel),
            None => surface.wheel_scrolled(wheel),
        }
    })
}

fn wheel_uptime_millis() -> u64 {
    use std::sync::OnceLock;
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    u64::try_from(EPOCH.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX)
}

pub(super) fn cancel_app_input(app: &mut AppShell<WgpuRenderer>) {
    cancel_surface_input(&mut app.primary());
}

pub(super) fn cancel_surface_input(surface: &mut SurfaceMut<'_, WgpuRenderer>) {
    surface.cancel_gesture();
    let _: bool = surface.on_ime_preedit("", None);
}

pub(super) fn note_primary_layout_update(
    tracker: Option<&DesktopImeTracker>,
    update: cranpose_app_shell::FrameUpdateResult,
) {
    if (update.structure_changed || update.content_moved)
        && let Some(tracker) = tracker
    {
        tracker.mark_dirty();
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "desktop text/IME/edit-menu sync in its module"
)]
impl App {
    pub(super) fn install_primary_text_input(
        &mut self,
        app: &mut AppShell<WgpuRenderer>,
        window: &Arc<dyn Window>,
    ) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if !self.settings.headless && !self.robot.drives() {
            self.primary_text.menu = Some(DesktopTextMenuBridge::install(&mut app.primary()));
        }
        self.primary_text.ime = Some(DesktopTextInput::install(&mut app.primary(), window));
    }

    pub(super) fn deliver_native_surface_event(
        &mut self,
        app: &mut AppShell<WgpuRenderer>,
        event_loop: &dyn ActiveEventLoop,
        native: &mut NativeWindowSurface,
        event: WindowEvent,
    ) -> Option<WindowEvent> {
        note_ime_window_event(Some(&native.ime), &event);
        if let Some(mut surface) = native_surface(app, native)
            && self.drag_and_drop.handle(
                event_loop,
                native.window.as_ref(),
                native.platform.scale_factor(),
                &event,
                &mut surface,
            )
        {
            return None;
        }
        if let WindowEvent::PointerButton { state, button, .. } = &event
            && !crate::winit_pointer::is_primary_pointer_button(button)
        {
            on_native_other_mouse_button(
                &self.native_window_platform_probe,
                app,
                native,
                (button, *state),
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                self.primary_text.menu.as_ref(),
            );
            return None;
        }
        let Some(mut surface) = native_surface(app, native) else {
            return Some(event);
        };
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                let context = SurfaceTextContext {
                    #[cfg(any(target_os = "macos", target_os = "windows"))]
                    window: native.window.as_ref(),
                    cursor_position: native.last_cursor_position,
                    #[cfg(any(target_os = "macos", target_os = "windows"))]
                    text_menu: self.primary_text.menu.as_ref(),
                    ime: Some(&native.ime),
                };
                if handle_surface_keyboard_input(
                    &mut surface,
                    self.current_modifiers,
                    event,
                    &context,
                ) {
                    native.window.request_redraw();
                }
            }
            WindowEvent::Ime(ime_event) => {
                dispatch_ime_event(&mut surface, ime_event);
            }
            WindowEvent::PointerLeft { .. } if native.active_drag.is_none() => {
                surface.cancel_gesture_unless_pressed();
            }
            event => return Some(event),
        }
        None
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(super) fn drain_pending_desktop_text_menu(&mut self) {
        let Some(app) = self.app.as_mut() else {
            return;
        };
        let active_root = app.active_root();
        match active_root {
            RootId::Primary => {
                let Some(window) = self.window.as_ref() else {
                    return;
                };
                if drain_pending_text_menu(
                    &mut app.primary(),
                    window.as_ref(),
                    self.primary_text.menu.as_ref(),
                ) {
                    if let Some(tracker) = &self.primary_text.ime {
                        tracker.mark_dirty();
                    }
                    self.last_frame_start_time = None;
                    request_redraw_once(window, &mut self.primary_redraw_pending);
                }
            }
            RootId::Window(node) => {
                if let Some(native) = self
                    .native_windows
                    .values_mut()
                    .find(|native| native.key.node() == node)
                    && let Some(mut surface) = native_surface(app, native)
                    && drain_pending_text_menu(
                        &mut surface,
                        native.window.as_ref(),
                        self.primary_text.menu.as_ref(),
                    )
                {
                    native.ime.mark_dirty();
                    native.last_frame_start_time = None;
                    native.window.request_redraw();
                }
            }
        }
    }

    pub(super) fn sync_desktop_ime(&mut self) {
        let Some(app) = self.app.as_mut() else {
            return;
        };
        if let (Some(window), Some(platform), Some(tracker)) =
            (&self.window, &self.platform, &self.primary_text.ime)
        {
            let scale = WindowScale::new(platform.scale_factor());
            sync_surface_ime(&mut app.primary(), (window.as_ref(), scale), tracker);
        }
        #[expect(
            clippy::iter_over_hash_type,
            reason = "each native window's IME sync is independent of visit order"
        )]
        for native in self.native_windows.values() {
            if native.ime.is_enabled()
                && let Some(mut surface) = native_surface(app, native)
            {
                let scale = WindowScale::new(native.platform.scale_factor());
                sync_surface_ime(&mut surface, (native.window.as_ref(), scale), &native.ime);
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn serve_macos_edit_menu(&mut self) {
        use crate::desktop::{
            macos_menu::EditMenuSyncKey,
            text_edit_menu::{build_menu_bar_model, dispatch_text_menu_action},
        };

        if !self.application_menu.is_installed() {
            return;
        }
        let Some(app) = self.app.as_mut() else {
            return;
        };
        let active_root = app.active_root();
        let Some(mut surface) = app.surface(active_root) else {
            return;
        };
        let mut changed = false;
        for action in self.application_menu.take_pending_actions() {
            changed |= dispatch_text_menu_action(&mut surface, action);
        }
        let sync_key = EditMenuSyncKey {
            active_root,
            selection: surface.text_selection_stamp(),
        };
        if self.application_menu.needs_model_sync(sync_key) {
            self.application_menu
                .sync_edit_model(sync_key, build_menu_bar_model(&mut surface));
        }
        if changed {
            match active_root {
                RootId::Primary => {
                    if let Some(tracker) = &self.primary_text.ime {
                        tracker.mark_dirty();
                    }
                    if let Some(window) = self.window.as_ref() {
                        self.last_frame_start_time = None;
                        request_redraw_once(window, &mut self.primary_redraw_pending);
                    }
                }
                RootId::Window(node) => {
                    if let Some(native) = self
                        .native_windows
                        .values_mut()
                        .find(|native| native.key.node() == node)
                    {
                        native.ime.mark_dirty();
                        native.last_frame_start_time = None;
                        native.window.request_redraw();
                    }
                }
            }
        }
    }
}
