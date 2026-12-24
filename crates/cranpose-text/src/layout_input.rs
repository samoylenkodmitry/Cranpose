use cranpose_ui_graphics::whole;

use crate::{
    layout_options::TextLayoutOptions, paragraph_placeholders::ParagraphPlaceholders,
    shaping_span::ShapingSpan, style::ParagraphStyle,
};

/// A paragraph to lay out and how.
#[derive(Clone, Debug)]
pub struct LayoutInput<'a> {
    /// The text.
    pub text: &'a str,
    /// The spans of the text, covering it in order with no gap.
    pub spans: &'a [ShapingSpan<'a>],
    /// The room that spans leave in their lines in place of their text.
    pub placeholders: Option<ParagraphPlaceholders<'a>>,
    /// The paragraph settings: direction, alignment and line height style.
    pub paragraph: &'a ParagraphStyle,
    /// The paragraph's lengths in pixels.
    pub lengths: ParagraphLengths,
    /// The narrowest the paragraph may be, in pixels.
    pub min_width: f32,
    /// The widest the paragraph may be, in pixels; infinite for lines that
    /// end only at line breaks. As Compose sizes a paragraph, it takes its
    /// max intrinsic width rounded up to whole device pixels, within these
    /// two, and the widest only when they are equal; its lines wrap at that
    /// width when they soft wrap, and ellipses cut to it.
    pub max_width: f32,
    /// Soft wrapping, the line limits and what shows where text overflows.
    pub options: TextLayoutOptions,
}

/// A paragraph style's lengths resolved to pixels.
#[derive(Clone, Copy, Debug)]
pub struct ParagraphLengths {
    /// The line height the style asks for, `None` for the fonts' own.
    pub line_height: Option<f32>,
    /// The indent of the first line of each paragraph.
    pub first_line_indent: f32,
    /// The indent of the other lines.
    pub rest_line_indent: f32,
    /// The least height of the paragraph, rounded to whole device pixels: that
    /// of its minimum lines. 0 for none.
    pub min_height: f32,
    /// Device pixels per pixel of the layout, finite and positive: line boxes
    /// round to whole device pixels, as Android's do.
    pub grid: f32,
    /// Which lengths along a line round to the grid.
    pub advances: AdvanceRounding,
}

/// Which lengths along a line round to whole device pixels, as Android rounds
/// them for text of `TextMotion::Static`. Where any does, a text measures at
/// the whole device pixels in its size and at no part of one more, letter
/// spacing and kerning too. A TrueType font whose `head` table asks for whole
/// sizes, as Roboto's does, draws at the nearest whole size. A build without
/// the `whole-advances` feature rounds none, and its layouts hold no trace of
/// the choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AdvanceRounding {
    /// None: glyphs advance as their font designs them.
    #[default]
    None,
    /// The advance the font gives each glyph, and no kerning of it: Android
    /// 11 and later.
    #[cfg(feature = "whole-advances")]
    Glyphs,
    /// The advance of each glyph with its kerning, and the letter spacing,
    /// whose larger half follows a cluster: up to Android 10.
    #[cfg(feature = "whole-advances")]
    GlyphsAndSpacing,
}

impl AdvanceRounding {
    // Whether glyphs advance by whole device pixels.
    #[inline]
    pub(crate) fn rounds_glyphs(self) -> bool {
        self != Self::None
    }

    // Whether kerning and letter spacing count in whole device pixels too.
    #[inline]
    pub(crate) fn rounds_spacing(self) -> bool {
        match self {
            Self::None => false,
            #[cfg(feature = "whole-advances")]
            Self::Glyphs => false,
            #[cfg(feature = "whole-advances")]
            Self::GlyphsAndSpacing => true,
        }
    }
}

impl ParagraphLengths {
    // How far past its wrap width a line may sum up to. The grid divides
    // whole device pixels into floats that are not exact, so the glyphs of a
    // line can sum up to a hair more than its width. `None` where advances
    // do not round.
    #[inline]
    pub(crate) fn fit_slack(&self) -> Option<f32> {
        let slack = 1.0 / 16.0 / self.grid;
        self.advances.rounds_glyphs().then_some(slack)
    }

    // `width` up to whole device pixels.
    #[inline]
    pub(crate) fn whole_width(&self, width: f32) -> f32 {
        let width = self.fit_slack().map_or(width, |slack| width - slack);
        whole::ceil(width * self.grid) / self.grid
    }

    // How far left of the middle of its `spacing` a cluster sits: half a
    // device pixel where the spacing is an odd count of them.
    #[inline]
    pub(crate) fn lead_short_of_half(&self, spacing: f32) -> f32 {
        if !self.advances.rounds_spacing() {
            return 0.0;
        }
        let half = whole::round(spacing * self.grid) / 2.0;
        (half - whole::floor(half)) / self.grid
    }
}

impl Default for ParagraphLengths {
    fn default() -> Self {
        Self {
            line_height: None,
            first_line_indent: 0.0,
            rest_line_indent: 0.0,
            min_height: 0.0,
            grid: 1.0,
            advances: AdvanceRounding::None,
        }
    }
}
