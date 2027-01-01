use std::fmt::Debug;

use cranpose_render_common::Renderer;
use cranpose_ui::{
    clipboard_session,
    selection_container::{self, ActiveSelectionState, TextSelection},
    text_field_focus::{self, FieldTextStamp},
};

use crate::SurfaceMut;

/// The text and selection of a surface's focused field and the selection of
/// its read-only container in use. Two equal stamps mean that nothing of it
/// changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSelectionStamp {
    field: Option<FieldTextStamp>,
    container: Option<TextSelection>,
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> SurfaceMut<'_, R>
where
    R: Renderer,
    R::Error: Debug,
{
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

    /// Snapshot of the active read-only selection container's state, if any.
    pub fn active_selection_state(&mut self) -> Option<ActiveSelectionState> {
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        selection_container::active_selection_state()
    }

    /// Names what is selected in this surface without reading the text, so a
    /// caller can ask after each event whether anything changed.
    pub fn text_selection_stamp(&mut self) -> TextSelectionStamp {
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        TextSelectionStamp {
            field: self
                .receives_focused_input()
                .then(text_field_focus::focused_text_stamp)
                .flatten(),
            container: selection_container::active_text_selection(),
        }
    }

    /// Copies the selected text from the active read-only selection container.
    pub fn on_copy_active_selection(&mut self) -> Option<String> {
        if self.inspector_owns_keyboard() {
            return None;
        }
        let _app_context = self.shell_app_ref().app_context.enter_scope();
        selection_container::copy_active_selection()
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
