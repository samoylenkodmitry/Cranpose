#[cfg(any(target_os = "macos", target_os = "windows", test))]
use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::SurfaceMut;
use cranpose_render_common::Renderer;
use cranpose_ui::PointerButton;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use cranpose_ui::{
    PlatformTextMenuHandler, Point, Rect, TextMenuAction as UiTextMenuAction, TextMenuMutability,
    TextMenuPrivacy, TextMenuRequest,
};
use winit::event::{ButtonSource, ElementState};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use winit::window::Window;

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

    pub(crate) const fn to_ui_action(self) -> Option<UiTextMenuAction> {
        match self {
            Self::Undo => Some(UiTextMenuAction::Undo),
            Self::Redo => Some(UiTextMenuAction::Redo),
            Self::Cut => Some(UiTextMenuAction::Cut),
            Self::Copy => Some(UiTextMenuAction::Copy),
            Self::Paste => Some(UiTextMenuAction::Paste),
            Self::Delete => Some(UiTextMenuAction::Delete),
            Self::SelectAll => Some(UiTextMenuAction::SelectAll),
            Self::TransformUppercase | Self::TransformLowercase | Self::TransformCapitalize => None,
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EditableFieldCapabilities {
    pub(crate) has_selection: bool,
    pub(crate) can_select_all: bool,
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

    pub(crate) const fn from_request(request: TextMenuRequest) -> Self {
        match request.mutability {
            TextMenuMutability::Editable => {
                let actions = request.actions;
                Self::new(TextEditTarget::Editable(EditableFieldCapabilities {
                    has_selection: actions.contains(UiTextMenuAction::Delete),
                    can_select_all: actions.contains(UiTextMenuAction::SelectAll),
                    is_password: matches!(request.privacy, TextMenuPrivacy::Secure),
                    clipboard_has_text: actions.contains(UiTextMenuAction::Paste),
                    can_undo: actions.contains(UiTextMenuAction::Undo),
                    can_redo: actions.contains(UiTextMenuAction::Redo),
                }))
            }
            TextMenuMutability::ReadOnly => {
                let actions = request.actions;
                Self::new(TextEditTarget::ReadOnlySelection(
                    ReadOnlySelectionCapabilities {
                        has_selection: actions.contains(UiTextMenuAction::Copy),
                        can_select_all: actions.contains(UiTextMenuAction::SelectAll),
                    },
                ))
            }
        }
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
                TextMenuAction::SelectAll => field.can_select_all,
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

// Records native text edit menu requests issued by `cranpose-ui`'s
// `PlatformTextMenuHandler` so the desktop event loop presents the modal OS
// popup only after input dispatch and snapshot commits finish.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub(crate) struct DesktopTextMenuBridge {
    pending: Rc<Cell<Option<TextMenuRequest>>>,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
struct DesktopTextMenuHandler {
    pending: Rc<Cell<Option<TextMenuRequest>>>,
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
impl PlatformTextMenuHandler for DesktopTextMenuHandler {
    fn present_text_menu(&self, request: TextMenuRequest) -> bool {
        self.pending.set(Some(request));
        true
    }

    fn dismiss_text_menu(&self) {
        self.pending.set(None);
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
impl DesktopTextMenuBridge {
    pub(crate) fn install<R>(surface: &mut SurfaceMut<'_, R>) -> Self
    where
        R: Renderer,
        R::Error: std::fmt::Debug,
    {
        let pending = Rc::new(Cell::new(None));
        surface.set_platform_text_menu(DesktopTextMenuHandler {
            pending: Rc::clone(&pending),
        });
        Self { pending }
    }

    pub(crate) fn take_pending(&self) -> Option<TextMenuRequest> {
        self.pending.take()
    }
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

#[cfg(any(target_os = "macos", test))]
pub(crate) fn build_menu_bar_model<R>(surface: &mut SurfaceMut<'_, R>) -> Option<TextEditMenuModel>
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    if let Some(model) = build_editable_menu_bar_model(surface) {
        return Some(model);
    }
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

#[cfg(any(target_os = "macos", test))]
fn build_editable_menu_bar_model<R>(surface: &mut SurfaceMut<'_, R>) -> Option<TextEditMenuModel>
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
    Some(TextEditMenuModel::new(TextEditTarget::Editable(
        EditableFieldCapabilities {
            has_selection: selected_len > 0,
            can_select_all: text_len > 0 && selected_len < text_len,
            is_password,
            clipboard_has_text: false,
            can_undo: surface.ime_field_can_undo(),
            can_redo: surface.ime_field_can_redo(),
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
    if let Some(ui_action) = action.to_ui_action() {
        let changed = surface.on_text_menu_action(ui_action);
        if changed
            && matches!(
                ui_action,
                UiTextMenuAction::Copy | UiTextMenuAction::SelectAll
            )
        {
            surface.sync_selection_to_primary();
        }
        return changed;
    }
    apply_text_transformation(surface, action)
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
pub(crate) fn popup_position_for_request(request: TextMenuRequest) -> Point {
    request
        .pointer_position
        .unwrap_or_else(|| anchor_from_rect(request.anchor_rect))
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

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn drain_pending_text_menu<R>(
    surface: &mut SurfaceMut<'_, R>,
    window: &dyn Window,
    bridge: Option<&DesktopTextMenuBridge>,
) -> bool
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    let Some(request) = bridge.and_then(DesktopTextMenuBridge::take_pending) else {
        return false;
    };
    let position = popup_position_for_request(request);
    let model = TextEditMenuModel::from_request(request);
    let chosen = present_native_popup(window, position, model);
    if request.pointer_position.is_some() {
        // Modal OS popup menus consume the matching button-up event.
        let _: bool = surface.mouse_button_released(PointerButton::Secondary);
    }
    if let Some(action) = chosen {
        let _: bool = dispatch_text_menu_action(surface, action);
    }
    true
}

// Dispatches non-primary mouse buttons: middle-click primary paste on Linux
// and pointer button forwarding to the surface (which routes secondary clicks
// through `PlatformTextMenuHandler` on macOS/Windows).
pub(crate) fn dispatch_other_mouse_button<R>(
    surface: &mut SurfaceMut<'_, R>,
    (button, state): (&ButtonSource, ElementState),
    cursor_position: Option<(f32, f32)>,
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
            _ => surface.mouse_button_pressed(button),
        },
        ElementState::Released => surface.mouse_button_released(button),
    }
}

#[cfg(test)]
#[path = "tests/text_edit_menu_tests.rs"]
mod tests;
