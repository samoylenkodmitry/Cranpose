use std::fmt::Debug;

use cranpose_core::{enter_event_handler_scope, run_in_mutable_snapshot};
use cranpose_render_common::Renderer;
use cranpose_ui::text_field_focus;

use crate::{AppShell, SurfaceMut};

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> SurfaceMut<'_, R>
where
    R: Renderer,
    R::Error: Debug,
{
    /// Inserts text that an input method typed (Android `commitText`
    /// semantics): in place of the composition, or else of the selection.
    /// Undo takes it back together with the typing around it, and alone when
    /// it comes through [`Self::on_paste`].
    /// Returns `true` if a text field consumed the text.
    pub fn on_ime_commit(&mut self, text: &str) -> bool {
        self.edit_by_ime(|| text_field_focus::dispatch_ime_commit(text))
    }

    /// Puts text that an input method typed in place of the bytes
    /// `start_bytes..end_bytes` of the focused field's text, as
    /// [`Self::on_ime_commit`] does in place of the selection.
    /// Returns `true` if a text field consumed the text.
    pub fn on_ime_replace(&mut self, start_bytes: usize, end_bytes: usize, text: &str) -> bool {
        self.edit_by_ime(|| text_field_focus::dispatch_ime_replace(start_bytes, end_bytes, text))
    }

    fn edit_by_ime(&mut self, edit: impl FnOnce() -> bool) -> bool {
        self.shell.app.app_context.notify_input_activity();
        if self.inspector_owns_keyboard() {
            return true;
        }
        let _event_handler = enter_event_handler_scope();
        let _app_context = self.shell.app.app_context.enter_scope();
        if !self.receives_focused_input() {
            return false;
        }
        let handled = run_in_mutable_snapshot(edit).unwrap_or(false);
        if handled {
            self.mark_dirty();
            self.shell.app.request_layout_pass();
        }
        handled
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> AppShell<R>
where
    R: Renderer,
    R::Error: Debug,
{
    /// Primary-surface form of [`SurfaceMut::on_ime_commit`].
    pub fn on_ime_commit(&mut self, text: &str) -> bool {
        self.primary().on_ime_commit(text)
    }

    /// Primary-surface form of [`SurfaceMut::on_ime_replace`].
    pub fn on_ime_replace(&mut self, start_bytes: usize, end_bytes: usize, text: &str) -> bool {
        self.primary().on_ime_replace(start_bytes, end_bytes, text)
    }
}
