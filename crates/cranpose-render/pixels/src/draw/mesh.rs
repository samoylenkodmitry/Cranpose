//! The picture of a layer, drawn on a mesh.

use cranpose_render_common::graph_scene::RenderDiagnostics;
use cranpose_ui_graphics::{
    BlendMode,
    space::{MeshPainter, MeshPicture, MeshPlace},
};

use super::{Target, UNIT, clip_rect_to_bounds};
use crate::{pixel::Pixel, scene::ImageDraw};

#[inline(never)]
pub(super) fn draw_on_mesh<P: Pixel>(
    target: &mut Target<'_, P>,
    draw: &ImageDraw,
    (place, picture): (&MeshPlace, &MeshPicture),
    diagnostics: &RenderDiagnostics,
) {
    let (Some(painter), Some(clip)) = (
        MeshPainter::linked(),
        clip_rect_to_bounds(place.reach(), draw.clip.rect(), target),
    ) else {
        return;
    };
    if draw.alpha <= 0.0 {
        return;
    }
    let plain = picture.image().is_opaque()
        && draw.alpha >= 1.0
        && draw.color_filter.is_none()
        && draw.blend_mode == BlendMode::SrcOver;
    painter.paint(
        place,
        picture,
        (clip.min_x..clip.max_x, clip.min_y..clip.max_y),
        &mut |y, columns, colors| {
            let row = target.row(y, columns.start, columns.end);
            for (pixel, color) in row.iter_mut().zip(colors) {
                if plain {
                    *pixel = P::opaque(*color);
                    continue;
                }
                let mut color = color.map(|channel| UNIT[usize::from(channel)]);
                if let Some(filter) = &draw.color_filter {
                    color = filter.apply_rgba(color);
                }
                color[3] *= draw.alpha.min(1.0);
                if color[3] > 0.0 {
                    let ink = P::paint(color, draw.blend_mode, diagnostics);
                    pixel.blend_paint(&ink, 1.0);
                }
            }
        },
    );
}
