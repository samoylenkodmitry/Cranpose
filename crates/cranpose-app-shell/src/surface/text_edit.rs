use std::fmt::Debug;

use cranpose_core::{enter_event_handler_scope, run_in_mutable_snapshot};
use cranpose_render_common::Renderer;
use cranpose_ui::{
    clipboard_session,
    selection_container::{self, ActiveSelectionState},
    text_field_focus::{self, NativeTextContextMenuRequest},
};
use cranpose_ui_graphics::Rect;

use crate::SurfaceMut;

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> SurfaceMut<'_, R>
where
    R: Renderer,
    R::Error: Debug,
{
    /// Routes secondary-click text context menus in this shell's app context to
    /// the desktop host instead of opening the in-tree clicked capsule.
    pub fn enable_native_text_context_menu(&mut self) {
        self.shell_app_ref()
            .app_context
            .enter(text_field_focus::enable_native_text_context_menu);
    }

    /// Restores the default in-tree secondary-click text context menu.
    pub fn disable_native_text_context_menu(&mut self) {
        self.shell_app_ref()
            .app_context
            .enter(text_field_focus::disable_native_text_context_menu);
    }

    /// Takes any pending native text context menu request recorded by a text
    /// field or selection container during secondary-button dispatch.
    pub fn take_pending_text_context_menu(&mut self) -> Option<NativeTextContextMenuRequest> {
        self.shell_app_ref()
            .app_context
            .enter(text_field_focus::take_pending_native_text_context_menu)
    }

    /// Window-space caret rectangle of the focused field in logical pixels,
    /// including for multi-line fields, or `None` when unavailable.
    pub fn ime_caret_window_rect(&mut self) -> Option<Rect> {
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        self.receives_focused_input()
            .then(text_field_focus::focused_caret_window_rect)
            .flatten()
    }

    /// Monotonic counter incremented on text-field edits and caret moves in
    /// this shell's app context.
    pub fn ime_edit_count(&self) -> u64 {
        self.shell_app_ref()
            .app_context
            .enter(text_field_focus::edit_count)
    }

    /// Whether the focused text field in this surface has an undo step available.
    pub fn ime_field_can_undo(&mut self) -> bool {
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        self.receives_focused_input() && text_field_focus::focused_can_undo()
    }

    /// Whether the focused text field in this surface has a redo step available.
    pub fn ime_field_can_redo(&mut self) -> bool {
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        self.receives_focused_input() && text_field_focus::focused_can_redo()
    }

    /// Undoes the last edit in this surface's focused text field.
    pub fn on_undo(&mut self) -> bool {
        if self.inspector_owns_keyboard() {
            return false;
        }
        let _event_handler = enter_event_handler_scope();
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        if !self.receives_focused_input() {
            return false;
        }
        let changed = run_in_mutable_snapshot(text_field_focus::dispatch_undo).unwrap_or(false);
        if changed {
            self.mark_dirty();
            self.shell_app().request_layout_pass();
        }
        changed
    }

    /// Redoes the last undone edit in this surface's focused text field.
    pub fn on_redo(&mut self) -> bool {
        if self.inspector_owns_keyboard() {
            return false;
        }
        let _event_handler = enter_event_handler_scope();
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        if !self.receives_focused_input() {
            return false;
        }
        let changed = run_in_mutable_snapshot(text_field_focus::dispatch_redo).unwrap_or(false);
        if changed {
            self.mark_dirty();
            self.shell_app().request_layout_pass();
        }
        changed
    }

    /// Deletes the active non-empty selection in this surface's focused text field.
    pub fn on_delete_selection(&mut self) -> bool {
        if self.inspector_owns_keyboard() {
            return false;
        }
        let _event_handler = enter_event_handler_scope();
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        if !self.receives_focused_input() {
            return false;
        }
        let changed =
            run_in_mutable_snapshot(text_field_focus::dispatch_delete_selection).unwrap_or(false);
        if changed {
            self.mark_dirty();
            self.shell_app().request_layout_pass();
        }
        changed
    }

    /// Selects all text in this surface's focused text field, or in the active
    /// read-only [`SelectionContainer`](cranpose_ui::widgets::SelectionContainer)
    /// when no text field holds focus.
    pub fn on_select_all(&mut self) -> bool {
        if self.inspector_owns_keyboard() {
            return false;
        }
        let _event_handler = enter_event_handler_scope();
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        let changed = if self.receives_focused_input()
            && run_in_mutable_snapshot(text_field_focus::dispatch_select_all).unwrap_or(false)
        {
            true
        } else {
            run_in_mutable_snapshot(selection_container::select_all_active_selection)
                .unwrap_or(false)
        };
        if changed {
            self.mark_dirty();
        }
        changed
    }

    /// Snapshot of the active read-only selection container's state, if any.
    pub fn active_selection_state(&mut self) -> Option<ActiveSelectionState> {
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        selection_container::active_selection_state()
    }

    /// Copies the selected text from the active read-only selection container.
    pub fn on_copy_active_selection(&mut self) -> Option<String> {
        if self.inspector_owns_keyboard() {
            return None;
        }
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        selection_container::copy_active_selection()
    }

    /// Window-space bounds of the active read-only selection container's first
    /// highlighted line, if any.
    pub fn active_selection_bounds(&mut self) -> Option<Rect> {
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        selection_container::active_selection_bounds()
    }

    /// Whether the shell's clipboard currently offers pasteable text.
    pub fn clipboard_can_paste(&self) -> bool {
        self.shell_app_ref()
            .app_context
            .enter(clipboard_session::clipboard_can_paste)
    }

    /// Reads text from the shell's clipboard, if available.
    pub fn clipboard_read_text(&self) -> Option<String> {
        self.shell_app_ref()
            .app_context
            .enter(clipboard_session::clipboard_read_text)
    }

    /// Writes `text` to the shell's clipboard.
    pub fn clipboard_write_text(&self, text: &str) {
        self.shell_app_ref()
            .app_context
            .enter(|| clipboard_session::clipboard_write_text(text));
    }

    /// Syncs this surface's focused text field or read-only selection to the
    /// Linux PRIMARY selection.
    pub fn sync_selection_to_primary(&mut self) {
        #[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
        {
            if let Some(text) = self.on_copy().or_else(|| self.on_copy_active_selection()) {
                self.shell().set_primary_selection(&text);
            }
        }
    }
}
