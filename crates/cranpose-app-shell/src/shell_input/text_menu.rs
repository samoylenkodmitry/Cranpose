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
    /// Handles paste event from platform clipboard.
    /// Returns `true` if a focused text field in this surface consumed the paste.
    pub fn on_paste(&mut self, text: &str) -> bool {
        self.shell.app.app_context.notify_input_activity();
        if self.inspector_owns_keyboard() {
            return true;
        }
        let _event_handler = enter_event_handler_scope();
        let _app_context = self.shell.app.app_context.enter_scope();
        self.on_paste_inner(text)
    }

    pub(super) fn on_paste_inner(&mut self, text: &str) -> bool {
        if !self.receives_focused_input() {
            return false;
        }
        let handled =
            run_in_mutable_snapshot(|| cranpose_ui::text_field_focus::dispatch_paste(text))
                .unwrap_or(false);

        if handled {
            self.mark_dirty();
            self.shell.app.request_layout_pass();
        }

        handled
    }

    /// Handles copy request from platform.
    /// Returns the selected text from this surface's focused field, or `None`.
    pub fn on_copy(&mut self) -> Option<String> {
        self.shell.app.app_context.notify_input_activity();
        if self.inspector_owns_keyboard() {
            return None;
        }
        let _app_context = self.shell.app.app_context.enter_scope();
        self.on_copy_inner()
    }

    pub(super) fn on_copy_inner(&mut self) -> Option<String> {
        if !self.receives_focused_input() {
            return None;
        }
        cranpose_ui::text_field_focus::dispatch_copy()
    }

    /// Handles cut request from platform.
    /// Returns the cut text from this surface's focused field, or `None`.
    pub fn on_cut(&mut self) -> Option<String> {
        self.shell.app.app_context.notify_input_activity();
        let _event_handler = enter_event_handler_scope();
        if self.inspector_owns_keyboard() {
            return None;
        }
        let _app_context = self.shell.app.app_context.enter_scope();
        self.on_cut_inner()
    }

    pub(super) fn on_cut_inner(&mut self) -> Option<String> {
        if !self.receives_focused_input() {
            return None;
        }
        let text =
            run_in_mutable_snapshot(cranpose_ui::text_field_focus::dispatch_cut).unwrap_or(None);

        if text.is_some() {
            self.mark_dirty();
            self.shell.app.request_layout_pass();
        }

        text
    }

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
        self.shell.app.app_context.notify_input_activity();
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
