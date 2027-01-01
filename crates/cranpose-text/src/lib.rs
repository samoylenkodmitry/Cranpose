#![doc = include_str!("../README.md")]

mod advance_scale;
/// Styled text: spans, links and string annotations.
pub mod annotated_string;
mod annotated_string_builder;
mod ascii_breaks;
/// The embedding levels of the Unicode bidirectional algorithm.
pub mod bidi_level;
mod body_lines;
mod break_finder;
mod break_leads;
mod caret_reader;
mod cluster_widths;
mod coverage;
/// Text decorations (underline, line through) and text shadows.
pub mod decoration;
mod ellipsis_at;
/// Font weight, style, family and synthesis settings.
pub mod font;
mod font_fallback;
/// Which typeface draws each part of a text: Compose's `FontFamily.Resolver`
/// with Android's fallback rules.
pub mod font_family_resolver;
/// OpenType feature settings, Compose's `fontFeatureSettings`.
pub mod font_feature;
mod font_hinting;
/// Glyph indices.
pub mod glyph_id;
mod glyph_ink;
/// Glyph outlines drawn as coverage.
pub mod glyph_outline;
mod glyph_scratch;
mod han_forms;
mod han_region;
#[cfg(feature = "hyphenation")]
mod hyphen_breaks;
/// The hyphenation patterns of each language, for the languages an app names
/// to [`Hyphenator::set_dictionaries`].
#[cfg(feature = "hyphenation")]
pub mod hyphenation_dictionaries;
#[cfg(feature = "hyphenation")]
pub mod hyphenator;
mod index_range;
/// Splitting text into the items a shaper takes.
pub mod itemizer;
mod laid_glyphs;
mod language_tag;
mod layout_body;
/// A paragraph to lay out and the lengths of its style.
pub mod layout_input;
/// Options that limit lines, control wrapping and choose the overflow behavior.
pub mod layout_options;
mod line_balancer;
pub mod line_box;
mod line_break;
mod line_breaker;
mod line_flags;
mod line_hold;
mod line_runs;
mod line_text;
/// Paragraphs in styles of their own, one below another.
pub mod multi_paragraph;
mod one_line;
/// Paragraph settings: alignment, direction, line breaking, hyphenation and indent.
pub mod paragraph;
mod paragraph_intrinsics;
mod paragraph_measures;
mod paragraph_placeholders;
/// Room left in a line of text for content that is not text.
pub mod placeholder;
mod placeholder_box;
mod plain_chars;
mod plain_glyphs;
mod plain_kerning;
mod render_body;
mod replaced_text;
/// What texts gave up, kept for the texts that change next.
pub mod retired;
/// Writing systems and the script runs of text.
pub mod script;
mod script_lookups;
mod shaped_glyphs;
mod shaped_item;
/// Shaping text items into glyphs with HarfRust.
pub mod shaper;
/// The stretches of a paragraph that shape alike.
pub mod shaping_span;
/// A text style shared by the texts that show it.
pub mod shared_text_style;
mod simple_glyf;
mod single_line_run;
mod small_one;
/// Text styles: `SpanStyle`, `ParagraphStyle` and `TextStyle`.
pub mod style;
/// The bold and the italic a layout's glyphs ask of faces that lack them.
pub mod synthesized_style;
/// A paragraph laid out in lines, and Compose's `TextLayoutResult` queries.
pub mod text_layout;
mod text_layout_body;
/// Laying paragraphs out in lines.
pub mod text_layouter;
/// A font loaded for text: Compose's `Typeface`.
pub mod typeface;
/// Text size units: scaled pixels and multiples of the font size.
pub mod unit;
/// The words of a text.
pub mod word_boundary;
mod word_cache;
mod word_split;

pub use annotated_string::{
    AnnotatedString, HashedPlainStr, LinkAnnotation, LinkKey, RangeStyle, RenderString,
    SpanBoundaries, StringAnnotation,
};
pub use bidi_level::BidiLevel;
pub use caret_reader::CaretReader;
pub use decoration::{Shadow, TextDecoration};
pub use font::{
    FileBackedFontFamily, FontFamily, FontFile, FontStyle, FontSynthesis, FontWeight,
    LoadedTypefacePath,
};
pub use font_family_resolver::{FontFamilyResolver, FontRequest};
pub use font_feature::{FontFeature, FontFeatureSettings, font_feature_settings};
pub use font_hinting::FontHinting;
pub use glyph_id::GlyphId;
pub use glyph_outline::{GlyphOutline, OutlineSegment, OutlineTransform};
pub use han_region::HanRegion;
#[cfg(feature = "hyphenation")]
pub use hyphenator::{HyphenationDictionary, HyphenationError, Hyphenator};
pub use itemizer::{Itemizer, TextItem};
pub use laid_glyphs::PlainRunGlyphs;
pub use layout_input::{AdvanceRounding, LayoutInput, ParagraphLengths};
pub use layout_options::{TextLayoutOptions, TextOptions, TextOverflow};
pub use line_box::{FontExtent, LineBox, line_box, paragraph_line_box};
pub use line_break::{LineBreak, LineBreakStrategy, LineBreakStrictness, WordBreak};
pub use multi_paragraph::{MultiParagraph, MultiParagraphInput, ParagraphInput};
pub use paragraph::{
    Hyphens, ResolvedTextDirection, TextAlign, TextDirection, TextIndent, resolve_text_direction,
};
pub use paragraph_intrinsics::ParagraphIntrinsics;
pub use paragraph_placeholders::ParagraphPlaceholders;
pub use placeholder::{Placeholder, PlaceholderVerticalAlign};
pub use retired::Retired;
pub use script::Script;
pub use shaped_glyphs::{GlyphOffset, ShapedGlyph, ShapedGlyphs};
pub use shaper::Shaper;
pub use shaping_span::ShapingSpan;
pub use shared_text_style::SharedTextStyle;
#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
pub use style::PlainTextStyleKey;
pub use style::{
    BaselineShift, LineHeightAlignment, LineHeightMode, LineHeightStyle, LineHeightTrim,
    LocaleList, ParagraphStyle, PlatformParagraphStyle, PlatformSpanStyle, PlatformTextStyle,
    SpanStyle, TextDrawStyle, TextGeometricTransform, TextMotion, TextShaping, TextStyle,
};
pub use synthesized_style::SynthesizedStyle;
pub use text_layout::{CaretDirection, GlyphRun, PlainGlyphRun, PositionedGlyph, TextLayout};
pub use text_layout_body::{CachedBody, CompactLayoutSummary, TextLayoutBody};
#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
pub use text_layouter::ShortPlainAsciiRequest;
pub use text_layouter::TextLayouter;
pub use typeface::{
    DecorationMetrics, FontBytes, FontFamilyKey, LineMetrics, Synthesis, Typeface, TypefaceError,
};
pub use unit::TextUnit;
pub use word_boundary::word_boundary;
