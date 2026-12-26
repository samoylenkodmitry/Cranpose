use cranpose_app_shell::SurfaceMut;
use cranpose_render_common::Renderer;
use cranpose_ui::{Point, PointerButton};

// Pastes the X11/Wayland PRIMARY selection at the cursor position into the
// focused text field on Linux middle-click.
pub(crate) fn paste_primary_selection<R>(
    surface: &mut SurfaceMut<'_, R>,
    cursor_position: Option<(f32, f32)>,
) -> bool
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    if let Some((x, y)) = cursor_position {
        let _: bool = surface.set_cursor(x, y);
    }
    let Some(text) = surface.shell().get_primary_selection() else {
        return false;
    };
    if text.is_empty() {
        return false;
    }
    surface.on_paste(&text)
}

// Opens the in-tree text context menu at the caret or active selection when
// `Key::Menu` or `Shift+F10` goes unhandled on Linux.
pub(crate) fn open_keyboard_context_menu<R>(
    surface: &mut SurfaceMut<'_, R>,
    fallback_cursor: Option<(f32, f32)>,
) -> bool
where
    R: Renderer,
    R::Error: std::fmt::Debug,
{
    let target = surface
        .ime_caret_window_rect()
        .or_else(|| surface.ime_field_bounds())
        .or_else(|| surface.active_selection_bounds())
        .map(|rect| Point::new(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5))
        .or_else(|| fallback_cursor.map(|(x, y)| Point::new(x, y)));
    let Some(point) = target else {
        return false;
    };
    let _: bool = surface.set_cursor(point.x, point.y);
    let pressed = surface.mouse_button_pressed(PointerButton::Secondary);
    let _: bool = surface.mouse_button_released(PointerButton::Secondary);
    pressed
}
