#[cfg(feature = "font-hinting")]
use read_fonts::model::{
    Font,
    glyph::outline::{DrawMemory, OutlineSource, PathSink},
};
#[cfg(feature = "font-hinting")]
use skrifa::{HintOptions, RasterTarget, ScalerFont};

/// How glyph outlines move onto the grid of pixels before they are drawn: the
/// `FontHinting` of Compose for desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontHinting {
    /// An outline keeps its shape.
    #[default]
    None,
    /// The flat tops and bottoms of an outline move onto whole rows of
    /// pixels, so a line of small text keeps sharp edges at the baseline and
    /// at the height of its letters. Nothing moves sideways and no advance
    /// changes. Desktop text on Linux draws this way.
    #[cfg(feature = "font-hinting")]
    Slight,
}

// Draws `glyph` of `font` at `size` pixels per em into `path`, in pixels with
// y growing up, its horizontal edges on whole rows. `None` for a glyph that
// has no outline or whose hints fail.
#[cfg(feature = "font-hinting")]
pub(crate) fn draw_slight(
    font: &Font,
    glyph: read_fonts::types::GlyphId,
    size: f32,
    path: &mut impl PathSink,
) -> Option<()> {
    // The font keeps what the hinter derives from it, for all its sizes. As
    // in FreeType, whose light target Skia asks for, the outlines of a CFF
    // font take their own hints and all others the automatic ones.
    let options = match font.outline_glyphs().underlying_source() {
        Some(OutlineSource::Cff | OutlineSource::Cff2) => HintOptions::interpreter(),
        _ => HintOptions::auto(),
    };
    let scaler = ScalerFont::hinted(
        font.clone(),
        size,
        options
            .with_target(RasterTarget::Light)
            .with_preserve_linear_metrics(true),
    );
    scaler
        .outline(glyph)?
        .draw(DrawMemory::Scratch, path)
        .ok()
        .map(drop)
}
