use cranpose_app_shell::{Key, KeyEvent, KeyEventType, SurfaceMut};
use cranpose_render_common::Renderer;
use cranpose_ui::PointerButton;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use cranpose_ui::{Point, Rect, text_field_focus::TextContextMenuKind};
use winit::{
    event::{ButtonSource, ElementState},
    window::Window,
};

use crate::winit_pointer::other_mouse_button;

#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TextMenuAction {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    SelectAll,
    TransformUppercase,
    TransformLowercase,
    TransformCapitalize,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
impl TextMenuAction {
    pub(crate) const fn command_id(self) -> usize {
        match self {
            Self::Undo => 1,
            Self::Redo => 2,
            Self::Cut => 3,
            Self::Copy => 4,
            Self::Paste => 5,
            Self::Delete => 6,
            Self::SelectAll => 7,
            Self::TransformUppercase => 8,
            Self::TransformLowercase => 9,
            Self::TransformCapitalize => 10,
        }
    }

    pub(crate) const fn from_command_id(id: usize) -> Option<Self> {
        match id {
            1 => Some(Self::Undo),
            2 => Some(Self::Redo),
            3 => Some(Self::Cut),
            4 => Some(Self::Copy),
            5 => Some(Self::Paste),
            6 => Some(Self::Delete),
            7 => Some(Self::SelectAll),
            8 => Some(Self::TransformUppercase),
            9 => Some(Self::TransformLowercase),
            10 => Some(Self::TransformCapitalize),
            _ => None,
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EditableFieldCapabilities {
    pub(crate) has_selection: bool,
    pub(crate) has_text: bool,
    pub(crate) all_selected: bool,
    pub(crate) is_password: bool,
    pub(crate) clipboard_has_text: bool,
    pub(crate) can_undo: bool,
    pub(crate) can_redo: bool,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReadOnlySelectionCapabilities {
    pub(crate) has_selection: bool,
    pub(crate) can_select_all: bool,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextEditTarget {
    Editable(EditableFieldCapabilities),
    ReadOnlySelection(ReadOnlySelectionCapabilities),
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextEditMenuModel {
    pub(crate) target: TextEditTarget,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
impl TextEditMenuModel {
    pub(crate) const fn new(target: TextEditTarget) -> Self {
        Self { target }
    }

    pub(crate) const fn is_editable(self) -> bool {
        matches!(self.target, TextEditTarget::Editable(_))
    }

    pub(crate) const fn is_enabled(self, action: TextMenuAction) -> bool {
        match self.target {
            TextEditTarget::Editable(field) => match action {
                TextMenuAction::Undo => field.can_undo,
                TextMenuAction::Redo => field.can_redo,
                TextMenuAction::Cut | TextMenuAction::Copy => {
                    field.has_selection && !field.is_password
                }
                TextMenuAction::Paste => field.clipboard_has_text,
                TextMenuAction::Delete => field.has_selection,
                TextMenuAction::SelectAll => field.has_text && !field.all_selected,
                TextMenuAction::TransformUppercase
                | TextMenuAction::TransformLowercase
                | TextMenuAction::TransformCapitalize => field.has_selection && !field.is_password,
            },
            TextEditTarget::ReadOnlySelection(selection) => match action {
                TextMenuAction::Copy => selection.has_selection,
                TextMenuAction::SelectAll => selection.can_select_all,
                TextMenuAction::Undo
                | TextMenuAction::Redo
                | TextMenuAction::Cut
                | TextMenuAction::Paste
                | TextMenuAction::Delete
                | TextMenuAction::TransformUppercase
                | TextMenuAction::TransformLowercase
                | TextMenuAction::TransformCapitalize => false,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeContextMenuMode {
    Disabled,
    Enabled,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) fn transform_text(text: &str, action: TextMenuAction) -> Option<String> {
    match action {
        TextMenuAction::TransformUppercase => Some(text.to_uppercase()),
        TextMenuAction::TransformLowercase => Some(text.to_lowercase()),
        TextMenuAction::TransformCapitalize => Some(capitalize_words(text)),
        _ => None,
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) fn capitalize_words(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut start_of_word = true;
    for ch in input.chars() {
        if ch.is_alphanumeric() {
            if start_of_word {
                for upper in ch.to_uppercase() {
                    out.push(upper);
                }
                start_of_word = false;
            } else {
                for lower in ch.to_lowercase() {
                    out.push(lower);
                }
            }
        } else {
            out.push(ch);
            start_of_word = true;
        }
    }
    out
}

pub(crate) fn is_context_menu_shortcut(event: &KeyEvent) -> bool {
    if event.type_() != KeyEventType::KeyDown {
        return false;
    }
    let modifiers = event.modifiers();
    if modifiers.ctrl || modifiers.alt || modifiers.meta {
        return false;
    }
    match event.key() {
        Key::Menu => !modifiers.shift,
        Key::F10 => modifiers.shift,
        _ => false,
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) fn build_menu_model<R>(surface: &mut SurfaceMut<'_, R>) -> Option<TextEditMenuModel>
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    if let Some(model) = build_editable_menu_model(surface, ClipboardCheck::ReadNow) {
        return Some(model);
    }
    build_readonly_menu_model(surface)
}

#[cfg(target_os = "macos")]
pub(crate) fn build_menu_bar_model<R>(surface: &mut SurfaceMut<'_, R>) -> Option<TextEditMenuModel>
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    if let Some(model) = build_editable_menu_model(surface, ClipboardCheck::DeferredToSystem) {
        return Some(model);
    }
    build_readonly_menu_model(surface)
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) fn build_menu_model_for_kind<R>(
    surface: &mut SurfaceMut<'_, R>,
    kind: TextContextMenuKind,
) -> Option<TextEditMenuModel>
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    match kind {
        TextContextMenuKind::EditableField => {
            build_editable_menu_model(surface, ClipboardCheck::ReadNow)
        }
        TextContextMenuKind::ReadOnlySelection => build_readonly_menu_model(surface),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipboardCheck {
    ReadNow,
    #[cfg(target_os = "macos")]
    DeferredToSystem,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn build_editable_menu_model<R>(
    surface: &mut SurfaceMut<'_, R>,
    clipboard_check: ClipboardCheck,
) -> Option<TextEditMenuModel>
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    let editor = surface.ime_editor_state()?;
    let text_len = editor.text.len();
    let sel_start = editor.selection_start.min(text_len);
    let sel_end = editor.selection_end.min(text_len);
    let selected_len = sel_end.saturating_sub(sel_start);
    let is_password =
        surface.ime_field_is_password() || editor.keyboard_options.keyboard_type.is_password();
    let clipboard_has_text = match clipboard_check {
        ClipboardCheck::ReadNow => surface.clipboard_can_paste(),
        #[cfg(target_os = "macos")]
        ClipboardCheck::DeferredToSystem => false,
    };
    Some(TextEditMenuModel::new(TextEditTarget::Editable(
        EditableFieldCapabilities {
            has_selection: selected_len > 0,
            has_text: text_len > 0,
            all_selected: text_len > 0 && selected_len == text_len,
            is_password,
            clipboard_has_text,
            can_undo: surface.ime_field_can_undo(),
            can_redo: surface.ime_field_can_redo(),
        },
    )))
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn build_readonly_menu_model<R>(surface: &mut SurfaceMut<'_, R>) -> Option<TextEditMenuModel>
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    let selection = surface.active_selection_state()?;
    if !selection.has_selection && !selection.can_select_all {
        return None;
    }
    Some(TextEditMenuModel::new(TextEditTarget::ReadOnlySelection(
        ReadOnlySelectionCapabilities {
            has_selection: selection.has_selection,
            can_select_all: selection.can_select_all,
        },
    )))
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) fn dispatch_text_menu_action<R>(
    surface: &mut SurfaceMut<'_, R>,
    action: TextMenuAction,
) -> bool
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    match action {
        TextMenuAction::Undo => surface.on_undo(),
        TextMenuAction::Redo => surface.on_redo(),
        TextMenuAction::Cut => {
            let Some(text) = surface.on_cut() else {
                return false;
            };
            surface.clipboard_write_text(&text);
            true
        }
        TextMenuAction::Copy => {
            let Some(text) = surface
                .on_copy()
                .or_else(|| surface.on_copy_active_selection())
            else {
                return false;
            };
            surface.clipboard_write_text(&text);
            surface.sync_selection_to_primary();
            true
        }
        TextMenuAction::Paste => {
            let Some(text) = surface.clipboard_read_text() else {
                return false;
            };
            surface.on_paste(&text)
        }
        TextMenuAction::Delete => surface.on_delete_selection(),
        TextMenuAction::SelectAll => {
            let changed = surface.on_select_all();
            if changed {
                surface.sync_selection_to_primary();
            }
            changed
        }
        TextMenuAction::TransformUppercase
        | TextMenuAction::TransformLowercase
        | TextMenuAction::TransformCapitalize => apply_text_transformation(surface, action),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn apply_text_transformation<R>(surface: &mut SurfaceMut<'_, R>, action: TextMenuAction) -> bool
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    let Some(editor) = surface.ime_editor_state() else {
        return false;
    };
    let Some(selected) = surface.on_copy() else {
        return false;
    };
    let Some(transformed) = transform_text(&selected, action) else {
        return false;
    };
    if transformed == selected {
        return false;
    }
    let start = editor.selection_start;
    if !surface.on_paste(&transformed) {
        return false;
    }
    let _: bool = surface.on_ime_set_selection(start, start.saturating_add(transformed.len()));
    surface.sync_selection_to_primary();
    true
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) fn anchor_from_rect(rect: Rect) -> Point {
    Point::new(rect.x, rect.y + rect.height)
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) fn context_menu_anchor_for_keyboard<R>(
    surface: &mut SurfaceMut<'_, R>,
    fallback_cursor: Option<(f32, f32)>,
) -> Option<Point>
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    if let Some(rect) = surface
        .ime_caret_window_rect()
        .or_else(|| surface.ime_field_bounds())
    {
        return Some(anchor_from_rect(rect));
    }
    if let Some(rect) = surface.active_selection_bounds() {
        return Some(anchor_from_rect(rect));
    }
    fallback_cursor.map(|(x, y)| Point::new(x, y))
}

#[cfg(target_os = "macos")]
fn present_native_popup(
    window: &dyn Window,
    position: Point,
    model: TextEditMenuModel,
) -> Option<TextMenuAction> {
    super::macos_text_menu::show_popup(window, position, model)
}

#[cfg(target_os = "windows")]
fn present_native_popup(
    window: &dyn Window,
    position: Point,
    model: TextEditMenuModel,
) -> Option<TextMenuAction> {
    super::windows_text_menu::show_popup(window, position, model)
}

// Dispatches non-primary mouse buttons: middle-click primary paste on Linux
// and native OS text context menus on macOS/Windows when a text widget asks
// for one without an app-level handler consuming the right-click.
pub(crate) fn dispatch_other_mouse_button<R>(
    surface: &mut SurfaceMut<'_, R>,
    window: &dyn Window,
    (button, state): (&ButtonSource, ElementState),
    cursor_position: Option<(f32, f32)>,
    mode: NativeContextMenuMode,
) -> bool
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    let Some(button) = other_mouse_button(button) else {
        return false;
    };
    match state {
        ElementState::Pressed => match button {
            PointerButton::Middle => {
                let pasted = {
                    #[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
                    {
                        super::linux_text_menu::paste_primary_selection(surface, cursor_position)
                    }
                    #[cfg(not(all(target_os = "linux", not(target_arch = "wasm32"))))]
                    {
                        let _ = cursor_position;
                        false
                    }
                };
                let pressed = surface.mouse_button_pressed(button);
                pasted || pressed
            }
            PointerButton::Secondary => {
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                {
                    let _: Option<_> = surface.take_pending_text_context_menu();
                    let pressed = surface.mouse_button_pressed(button);
                    if mode == NativeContextMenuMode::Enabled
                        && let Some(request) = surface.take_pending_text_context_menu()
                        && let Some(model) = build_menu_model_for_kind(surface, request.kind)
                    {
                        let chosen = present_native_popup(window, request.position, model);
                        // Modal OS popup menus consume the matching button-up event.
                        let _: bool = surface.mouse_button_released(PointerButton::Secondary);
                        if let Some(action) = chosen {
                            let _: bool = dispatch_text_menu_action(surface, action);
                        }
                        return true;
                    }
                    pressed
                }
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                {
                    let _ = (window, mode);
                    surface.mouse_button_pressed(button)
                }
            }
            _ => surface.mouse_button_pressed(button),
        },
        ElementState::Released => surface.mouse_button_released(button),
    }
}

pub(crate) fn handle_unhandled_context_menu_key<R>(
    surface: &mut SurfaceMut<'_, R>,
    window: &dyn Window,
    event: &KeyEvent,
    fallback_cursor: Option<(f32, f32)>,
    mode: NativeContextMenuMode,
) -> bool
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    if !is_context_menu_shortcut(event) {
        return false;
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        if mode != NativeContextMenuMode::Enabled {
            return false;
        }
        let Some(model) = build_menu_model(surface) else {
            return false;
        };
        let Some(anchor) = context_menu_anchor_for_keyboard(surface, fallback_cursor) else {
            return false;
        };
        if let Some(action) = present_native_popup(window, anchor, model) {
            let _: bool = dispatch_text_menu_action(surface, action);
        }
        true
    }
    #[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
    {
        let _ = (window, mode);
        super::linux_text_menu::open_keyboard_context_menu(surface, fallback_cursor)
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_arch = "wasm32"))
    )))]
    {
        let _ = (surface, window, fallback_cursor, mode);
        false
    }
}

#[cfg(test)]
#[path = "tests/text_edit_menu_tests.rs"]
mod tests;
