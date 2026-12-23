// The path methods of a draw scope. They belong to `dyn DrawScope` and not
// to the trait: a method of the trait sits in the table of every scope, so
// the linker keeps it in an app that draws no path.

use crate::{
    BlendMode, Brush, DrawScope, Rect, VectorPath,
    path::{DrawStyle, Path},
    path_recording::{record_path, record_vector_path},
    vector_path_mask::PathSide,
};

#[expect(
    clippy::needless_pass_by_value,
    reason = "Compose's drawPath takes its brush by value; the recording reads it"
)]
impl dyn DrawScope + '_ {
    /// Fills or strokes `path` with `brush`: Compose's
    /// `drawPath(path, brush, style)`. A fill closes every contour and
    /// rasterizes it as `draw_vector_path` does. A
    /// stroke covers each flattened edge as a line, capped at an open
    /// contour's ends and joined at its corners as [`crate::for_each_stroke_line`]
    /// describes; a dashed stroke covers the dashes its effect cuts. A stroke
    /// that is not opaque, or blends other than source-over, fills what its
    /// lines cover once, so its corners are no deeper than its edges.
    pub fn draw_path(&mut self, path: &Path, brush: Brush, style: DrawStyle) {
        self.draw_path_blend(path, brush, style, BlendMode::SrcOver);
    }

    /// As `draw_path`, composited with `blend_mode` instead of `SrcOver`.
    pub fn draw_path_blend(
        &mut self,
        path: &Path,
        brush: Brush,
        style: DrawStyle,
        blend_mode: BlendMode,
    ) {
        let size = self.size();
        record_path(&mut self.recorder(), size, path, &brush, style, blend_mode);
    }

    /// Fills a parsed SVG path in scope coordinates (path units are dp).
    ///
    /// The fill is rasterized on the CPU into a supersampled, anti-aliased
    /// bitmap covering the path bounds and drawn as an image primitive, so
    /// it works on every render backend. Parse the path once with
    /// [`crate::VectorPath::parse`] and redraw it per frame. A gradient brush
    /// resolves against the scope's size, as other fills do.
    pub fn draw_vector_path(&mut self, path: &VectorPath, brush: Brush) {
        let area = Rect::from_size(self.size());
        record_vector_path(
            &mut self.recorder(),
            path,
            &brush,
            area,
            BlendMode::SrcOver,
            PathSide::Inside,
        );
    }

    /// Parses SVG path data (the `d` attribute syntax: `M/m L/l H/h V/v
    /// C/c S/s Q/q T/t A/a Z/z`) and fills it. Invalid path data draws
    /// nothing. Prefer [`crate::VectorPath::parse`] +
    /// `draw_vector_path` to avoid re-parsing
    /// and to surface parse errors.
    pub fn draw_svg_path(&mut self, d: &str, brush: Brush) {
        if let Ok(path) = VectorPath::parse(d) {
            self.draw_vector_path(&path, brush);
        }
    }
}
