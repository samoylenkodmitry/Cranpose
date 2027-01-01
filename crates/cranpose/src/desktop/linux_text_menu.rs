use cranpose_app_shell::SurfaceMut;
use cranpose_render_common::Renderer;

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
