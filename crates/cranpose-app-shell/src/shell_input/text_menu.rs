use std::fmt::Debug;

use cranpose_core::{enter_event_handler_scope, run_in_mutable_snapshot};
use cranpose_render_common::Renderer;
use cranpose_ui::{
    PlatformTextMenuHandler, TextEditingPlatform, TextMenuAction, clear_platform_text_menu_handler,
    dispatch_text_menu_action, set_platform_text_menu_handler, set_text_editing_platform,
};

use crate::{AppShell, SurfaceMut};

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> SurfaceMut<'_, R>
where
    R: Renderer,
    R::Error: Debug,
{
    /// Installs a native platform text edit menu handler for this app context.
    pub fn set_platform_text_menu(&mut self, handler: impl PlatformTextMenuHandler + 'static) {
        let _app_context = self.shell.app.app_context.enter_scope();
        set_platform_text_menu_handler(handler);
    }

    /// Removes the installed platform text edit menu handler, restoring
    /// Cranpose's built-in floating text edit menu fallback.
    pub fn clear_platform_text_menu(&mut self) {
        let _app_context = self.shell.app.app_context.enter_scope();
        clear_platform_text_menu_handler();
    }

    /// Dispatches an action chosen from a native platform text edit menu to the
    /// focused text field or active selection container in this surface.
    pub fn on_text_menu_action(&mut self, action: TextMenuAction) -> bool {
        if self.inspector_owns_keyboard() {
            return false;
        }
        let _event_handler = enter_event_handler_scope();
        let _app_context = self.shell.app.app_context.enter_scope();
        let handled =
            run_in_mutable_snapshot(|| dispatch_text_menu_action(action)).unwrap_or(false);
        if handled {
            self.mark_dirty();
            self.shell.app.request_layout_pass();
        }
        handled
    }

    /// Configures the keyboard text-editing shortcut convention for this app
    /// context (for example [`TextEditingPlatform::MacOs`] on macOS web hosts).
    pub fn set_text_editing_platform(&mut self, platform: TextEditingPlatform) {
        let _app_context = self.shell.app.app_context.enter_scope();
        set_text_editing_platform(platform);
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> AppShell<R>
where
    R: Renderer,
    R::Error: Debug,
{
    /// Primary-surface form of [`SurfaceMut::set_platform_text_menu`].
    pub fn set_platform_text_menu(&mut self, handler: impl PlatformTextMenuHandler + 'static) {
        self.primary().set_platform_text_menu(handler);
    }

    /// Primary-surface form of [`SurfaceMut::clear_platform_text_menu`].
    pub fn clear_platform_text_menu(&mut self) {
        self.primary().clear_platform_text_menu();
    }

    /// Primary-surface form of [`SurfaceMut::on_text_menu_action`].
    pub fn on_text_menu_action(&mut self, action: TextMenuAction) -> bool {
        self.primary().on_text_menu_action(action)
    }

    /// Primary-surface form of [`SurfaceMut::set_text_editing_platform`].
    pub fn set_text_editing_platform(&mut self, platform: TextEditingPlatform) {
        self.primary().set_text_editing_platform(platform);
    }
}
