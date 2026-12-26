// The text engine on the repository's fonts.

#[cfg(feature = "whole-advances")]
mod advance_rounding;
mod ascii_fast_parity;
mod default_tracking;
mod even_lines;
mod font_family_resolver;
mod font_feature;
mod fonts;
mod glyph_outline;
mod harfrust_oracle;
#[cfg(feature = "hyphenation")]
mod hyphenation;
mod intrinsics;
mod itemizer;
mod line_box_pixels;
mod line_break;
mod line_caret_cursor;
mod one_line;
mod paragraph_lengths;
mod paragraph_width;
mod plain_words;
mod shaper;
mod text_layout;
mod text_overflow;
mod text_queries;
mod typeface;
mod width_hold;
mod word_cache;
