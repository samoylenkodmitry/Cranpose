// The text engine on the repository's fonts.

#[cfg(feature = "whole-advances")]
mod advance_rounding;
mod ascii_fast_parity;
mod collection;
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
mod one_line;
mod paragraph_lengths;
mod paragraph_width;
mod plain_words;
mod retired_strings;
mod shaper;
#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
mod short_ascii_parity;
mod text_layout;
mod text_overflow;
mod text_queries;
mod typeface;
mod width_hold;
mod word_cache;
