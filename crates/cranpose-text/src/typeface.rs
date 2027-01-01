use std::{
    hash::{BuildHasher, Hash, Hasher},
    ptr,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use cranpose_ui_graphics::float::is_finite_positive;
use foldhash::fast::FixedState;
use read_fonts::{
    FontRef, TableProvider,
    model::{Blob, Font, Source, Variation, attribute::Style, metrics::GlyphExtents, name::NameId},
    tables::head::Flags,
    types::{Fixed, GlyphId as FontGlyphId, Tag},
};
use smallvec::SmallVec;

use crate::{
    coverage::Coverage,
    font::{FontFamily, FontStyle, FontSynthesis, FontWeight},
    glyph_id::GlyphId,
    glyph_ink::GlyphInks,
    han_forms::HanForms,
    simple_glyf::{self, GlyfTables},
};

/// The bytes a typeface is read from.
pub enum FontBytes {
    /// Bytes that live as long as the process, such as an embedded font or a
    /// font file read once: the typeface reads them in place.
    Static(&'static [u8]),
    /// A font file the process keeps mapped into memory. The typeface reads
    /// the parts that text needs and knows the font by its length and its
    /// first 4 KiB, which hold the checksum of each table.
    Mapped(&'static [u8]),
    /// Bytes the typeface takes over.
    Owned(Vec<u8>),
}

impl FontBytes {
    /// The font file's bytes.
    pub fn as_slice(&self) -> &[u8] {
        match self {
            Self::Static(bytes) | Self::Mapped(bytes) => bytes,
            Self::Owned(bytes) => bytes,
        }
    }
}

impl From<&'static [u8]> for FontBytes {
    fn from(bytes: &'static [u8]) -> Self {
        Self::Static(bytes)
    }
}

impl<const N: usize> From<&'static [u8; N]> for FontBytes {
    fn from(bytes: &'static [u8; N]) -> Self {
        Self::Static(bytes)
    }
}

impl From<Vec<u8>> for FontBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Owned(bytes)
    }
}

/// The identity an app-supplied typeface was registered under.
///
/// `FontFamily::FileBacked` and `FontFamily::LoadedTypeface` name a typeface by
/// its files rather than by a name inside the font, so resolution cannot
/// compare strings from the `name` table. Hashing the `FontFamily` value once
/// at registration and once per resolve keeps the two sides in step without
/// walking path lists on every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontFamilyKey(u64);

impl FontFamilyKey {
    /// Returns the key of `family`, the same for equal families.
    pub fn of(family: &FontFamily) -> Self {
        Self(HASH_STATE.hash_one(family))
    }
}

/// Why bytes could not become a typeface.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum TypefaceError {
    /// The bytes are not a font this crate reads.
    #[error("the bytes are not a readable font")]
    InvalidFont,
    /// A variation names an axis the font lacks, or a value outside its range.
    #[error("variation {tag:?} is not an axis of the font, or lies outside its range")]
    InvalidVariation {
        /// The axis tag of the variation.
        tag: [u8; 4],
    },
}

/// A font loaded for text at one location in its design space, with the
/// family names, weight and style text chooses it by: Compose's `Typeface`.
/// Clones share one load; two typefaces are equal when they draw the same
/// glyphs, from the same bytes at the same axis positions.
#[derive(Clone)]
pub struct Typeface(Arc<Loaded>);

impl PartialEq for Typeface {
    fn eq(&self, other: &Self) -> bool {
        self.same(other) || self.0.content_hash == other.0.content_hash
    }
}

struct Loaded {
    font: Font,
    // Which font of its file it is: one of a collection, 0 else.
    index: u32,
    families: Box<[String]>,
    registered_family: Option<FontFamilyKey>,
    weight: FontWeight,
    style: FontStyle,
    // The weights the typeface draws: its `wght` axis range when it was read
    // without a declaration, otherwise its one weight.
    weights: (f32, f32),
    // Whether an `ital` or `slnt` axis lets the typeface draw italic as well.
    italic_axis: bool,
    // The `wght`, `ital` and `slnt` axes a font read without a declaration
    // draws a weight and style on; none for a registered one, which its
    // declaration instanced.
    style_axes: SmallVec<[StyleAxis; 3]>,
    is_color: bool,
    takes_whole_sizes: bool,
    units_per_em: u16,
    // The axis positions the typeface is instanced at, sorted by tag.
    variations: Box<[([u8; 4], f32)]>,
    content_hash: u64,
    found: Found,
    // The normal track of the font's `trak` table: the tracking in ems at
    // each point size it lists, ascending; empty without one.
    tracking: Box<[(f32, f32)]>,
    // The glyph of the space, whose advance justification stretches.
    space: Option<GlyphId>,
}

// What a typeface reads of its font on first use.
#[derive(Default)]
struct Found {
    coverage: OnceLock<Coverage>,
    glyf: OnceLock<Option<GlyfTables>>,
    // Which glyphs put ink past their advance or the font's lines, read as
    // layouts meet them.
    inks: OnceLock<GlyphInks>,
    han_forms: OnceLock<HanForms>,
}

impl Typeface {
    /// Reads `bytes` as a typeface no family was declared for: its weight,
    /// style and family names come from the font.
    pub fn from_bytes(bytes: impl Into<FontBytes>) -> Result<Self, TypefaceError> {
        Self::from_collection(bytes, 0)
    }

    /// Reads the font `index` of a collection, a file with several fonts such
    /// as the system's `.ttc` files, as [`Typeface::from_bytes`] reads a file
    /// with one. A file with one font holds it at 0.
    pub fn from_collection(bytes: impl Into<FontBytes>, index: u32) -> Result<Self, TypefaceError> {
        let bytes = bytes.into();
        Self::undeclared(bytes_hash(&bytes), blob(bytes), index)
    }

    /// Reads the font of a collection that has the PostScript name `name`, by
    /// which CoreText tells its fonts apart.
    pub fn from_collection_by_name(
        bytes: impl Into<FontBytes>,
        name: &str,
    ) -> Result<Self, TypefaceError> {
        let bytes = bytes.into();
        let (bytes_hash, blob) = (bytes_hash(&bytes), blob(bytes));
        let index = (0..)
            .map_while(|index| Font::new(blob.clone(), index))
            .position(|font| has_postscript_name(&font, name))
            .and_then(|index| u32::try_from(index).ok())
            .ok_or(TypefaceError::InvalidFont)?;
        Self::undeclared(bytes_hash, blob, index)
    }

    fn undeclared(bytes_hash: u64, blob: Blob, index: u32) -> Result<Self, TypefaceError> {
        let content_hash = content_hash(bytes_hash, index, &[]);
        let font = Font::new(blob, index).ok_or(TypefaceError::InvalidFont)?;
        let weight = (&font.tables())
            .os2()
            .ok()
            .and_then(|os2| FontWeight::try_new(os2.us_weight_class()))
            .unwrap_or_default();
        let style = match font.default_attributes().style {
            Style::Normal => FontStyle::Normal,
            Style::Italic | Style::Oblique(_) => FontStyle::Italic,
        };
        let style_axes = style_axes(&font);
        let axis = |tag: &[u8; 4]| style_axes.iter().find(|axis| axis.tag == *tag);
        let default_weight = f32::from(weight.value());
        let weights = axis(b"wght").map_or((default_weight, default_weight), |axis| {
            (axis.min.max(1.0), axis.max.min(1000.0))
        });
        let italic_axis = axis(b"ital").is_some_and(|axis| axis.max >= 1.0)
            || axis(b"slnt").is_some_and(|axis| axis.min < 0.0);
        Ok(Self(Arc::new(Loaded {
            families: family_names(&font),
            registered_family: None,
            weight,
            style,
            weights,
            italic_axis,
            style_axes,
            index,
            is_color: is_color(&font, index),
            takes_whole_sizes: cfg!(feature = "whole-advances") && takes_whole_sizes(&font),
            units_per_em: font.units_per_em(),
            variations: Box::default(),
            content_hash,
            found: Found::default(),
            tracking: normal_track(&font),
            space: space_glyph(&font),
            font,
        })))
    }

    /// Reads `bytes` as a typeface an app registered under `family`,
    /// declaring `weight` and `style` for it, as a Compose `Font(resId,
    /// weight, style)` entry does: the declaration wins over the font's own
    /// values, and a variable font is instanced on its `wght`, `ital` and
    /// `slnt` axes, so one file backs a whole family. The explicit
    /// `variations` then win over the declared positions; a variation of an
    /// axis the font lacks, or outside that axis's range, fails.
    pub fn from_registered(
        family: &FontFamily,
        weight: FontWeight,
        style: FontStyle,
        bytes: impl Into<FontBytes>,
        variations: &[([u8; 4], f32)],
    ) -> Result<Self, TypefaceError> {
        Self::declared(family, weight, style, bytes.into(), variations)
    }

    fn declared(
        family: &FontFamily,
        weight: FontWeight,
        style: FontStyle,
        bytes: FontBytes,
        variations: &[([u8; 4], f32)],
    ) -> Result<Self, TypefaceError> {
        let bytes_hash = bytes_hash(&bytes);
        let font = Font::new(blob(bytes), 0).ok_or(TypefaceError::InvalidFont)?;
        let mut applied = declared_variations(&style_axes(&font), weight, style);
        for &(tag, value) in variations {
            let valid = value.is_finite()
                && font.axes().iter().any(|axis| {
                    axis.tag() == Tag::new(&tag)
                        && (axis.min_value()..=axis.max_value()).contains(&value)
                });
            if !valid {
                return Err(TypefaceError::InvalidVariation { tag });
            }
            applied.retain(|(existing, _)| *existing != tag);
            applied.push((tag, value));
        }
        applied.sort_unstable_by_key(|(tag, _)| *tag);
        let content_hash = content_hash(bytes_hash, 0, &applied);
        let font = if applied.is_empty() {
            font
        } else {
            font.instance_builder()
                .variations(
                    applied
                        .iter()
                        .map(|(tag, value)| Variation::new(Tag::new(tag), *value)),
                )
                .build()
        };
        let declared_weight = f32::from(weight.value());
        Ok(Self(Arc::new(Loaded {
            families: family_names(&font),
            registered_family: Some(FontFamilyKey::of(family)),
            weight,
            style,
            weights: (declared_weight, declared_weight),
            italic_axis: false,
            style_axes: SmallVec::new(),
            index: 0,
            is_color: is_color(&font, 0),
            takes_whole_sizes: cfg!(feature = "whole-advances") && takes_whole_sizes(&font),
            units_per_em: font.units_per_em(),
            variations: applied.into_boxed_slice(),
            content_hash,
            found: Found::default(),
            tracking: normal_track(&font),
            space: space_glyph(&font),
            font,
        })))
    }

    /// The family names the font's `name` table gives it, typographic family
    /// first.
    pub fn family_names(&self) -> &[String] {
        &self.0.families
    }

    /// Whether the text engine reads the glyphs of the font: the outlines of a
    /// `glyf`, `CFF` or `CFF2` table or, with the `color-glyphs` feature, the
    /// pictures of a `CBDT` or `sbix` table. Another font, such as Apple's
    /// PingFang with its `hvgl` table, draws nothing.
    pub fn is_drawable(&self) -> bool {
        let pictures = font_tables(&self.0.font, self.0.index).is_some_and(|font| {
            [*b"CBDT", *b"sbix"]
                .iter()
                .any(|tag| font.table_data(Tag::new(tag)).is_some())
        });
        if pictures {
            cfg!(feature = "color-glyphs")
        } else {
            self.0.font.outline_glyphs().source().is_some()
        }
    }

    /// The family the typeface was registered under, `None` for one read
    /// with [`Typeface::from_bytes`].
    pub fn registered_family(&self) -> Option<FontFamilyKey> {
        self.0.registered_family
    }

    /// The weight text chooses the typeface by.
    pub fn weight(&self) -> FontWeight {
        self.0.weight
    }

    /// The style text chooses the typeface by.
    pub fn style(&self) -> FontStyle {
        self.0.style
    }

    /// Whether the font draws glyphs in color (a `COLR`, `CBDT`, `sbix` or
    /// `SVG` table), as emoji fonts do.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn is_color(&self) -> bool {
        self.0.is_color
    }

    // Which font of its file the typeface is.
    pub(crate) fn index(&self) -> u32 {
        self.0.index
    }

    // Whether the font asks for sizes of whole device pixels alone.
    pub(crate) fn takes_whole_sizes(&self) -> bool {
        self.0.takes_whole_sizes
    }

    /// What Compose synthesizes for text in `weight` and `style` drawn with
    /// this typeface, as `synthesis` allows: a bold for a weight of 600 or
    /// more when the typeface draws none that heavy, and an italic when it
    /// draws none.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn synthesis(
        &self,
        weight: FontWeight,
        style: FontStyle,
        synthesis: FontSynthesis,
    ) -> Synthesis {
        const BOLD: u16 = 600;
        Synthesis {
            bold: matches!(synthesis, FontSynthesis::All | FontSynthesis::Weight)
                && weight.value() >= BOLD
                && self.0.weights.1 < f32::from(BOLD),
            italic: matches!(synthesis, FontSynthesis::All | FontSynthesis::Style)
                && style == FontStyle::Italic
                && !self.draws(FontStyle::Italic),
        }
    }

    // The weights the typeface draws, lowest and highest.
    pub(crate) fn weights(&self) -> (f32, f32) {
        self.0.weights
    }

    // Whether the typeface draws `style`.
    pub(crate) fn draws(&self, style: FontStyle) -> bool {
        self.0.style == style || self.0.italic_axis
    }

    // The characters the font maps to glyphs, read from the `cmap` on first use.
    pub(crate) fn coverage(&self) -> &Coverage {
        self.0
            .found
            .coverage
            .get_or_init(|| Coverage::of(&self.0.font))
    }

    // The regional forms the font draws Han characters in, read on first use.
    pub(crate) fn han_forms(&self) -> HanForms {
        *self
            .0
            .found
            .han_forms
            .get_or_init(|| HanForms::of_font(&self.0.font, &self.0.families))
    }

    /// The axis positions the typeface is instanced at, sorted by tag.
    pub fn variations(&self) -> &[([u8; 4], f32)] {
        &self.0.variations
    }

    /// A hash of the font's bytes and its axis positions: equal for two
    /// loads of one instance.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn content_hash(&self) -> u64 {
        self.0.content_hash
    }

    /// The font's design units in an em.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn units_per_em(&self) -> u16 {
        self.0.units_per_em
    }

    /// The font's line metrics at the instance, in design units: the
    /// typographic line when the font asks for it with `USE_TYPO_METRICS`,
    /// otherwise the `hhea` line, as Skia and FreeType read them.
    #[inline(never)]
    pub fn line_metrics(&self) -> LineMetrics {
        let metrics = self.0.font.metrics();
        metrics
            .h_line()
            .map_or_else(LineMetrics::default, |line| LineMetrics {
                ascent: line.ascender.to_f32(),
                descent: line.descender.to_f32(),
                line_gap: line.line_gap.to_f32(),
            })
    }

    /// Where the font draws an underline and a line through its text, in
    /// design units: its `post` underline and `OS/2` strikeout, or Skia's
    /// defaults for a font without them.
    pub fn decoration_metrics(&self) -> DecorationMetrics {
        let metrics = self.0.font.style_metrics();
        let em = f32::from(self.units_per_em());
        let top = |decoration: Option<read_fonts::model::metrics::Decoration>,
                   default: (f32, f32)| {
            decoration.map_or(default, |decoration| {
                (-decoration.position.to_f32(), decoration.thickness.to_f32())
            })
        };
        let (underline_top, underline_thickness) = top(metrics.underline, (em / 9.0, em / 18.0));
        let (strike_through_top, strike_through_thickness) =
            top(metrics.strike_through, (-em * 6.0 / 21.0, em / 18.0));
        DecorationMetrics {
            underline_top,
            underline_thickness,
            strike_through_top,
            strike_through_thickness,
        }
    }

    // The font's default tracking at `size` pixels per em, in pixels: its
    // normal track interpolated between the point sizes it lists, held at
    // either end; zero for a font without a `trak` table.
    pub(crate) fn tracking(&self, size: f32) -> f32 {
        let track = &self.0.tracking;
        if track.is_empty() || !is_finite_positive(size) {
            return 0.0;
        }
        self.tracked(size)
    }

    // `tracking` of a font with a `trak` table. Out of line, as most fonts
    // have none.
    #[inline(never)]
    fn tracked(&self, size: f32) -> f32 {
        let track = &self.0.tracking;
        let above = track.partition_point(|&(point_size, _)| point_size < size);
        let em = match (
            above.checked_sub(1).map(|below| track[below]),
            track.get(above),
        ) {
            (Some((low_size, low)), Some(&(high_size, high))) => {
                low + (high - low) * (size - low_size) / (high_size - low_size)
            }
            (Some((_, em)), None) | (None, Some(&(_, em))) => em,
            (None, None) => 0.0,
        };
        em * size
    }

    /// The glyph the font maps `ch` to, `None` when it has none.
    pub fn glyph(&self, ch: char) -> Option<GlyphId> {
        self.0
            .font
            .charmap()
            .map_unicode(ch)
            .map(|glyph| GlyphId(glyph.to_u32()))
    }

    // The glyph of the space.
    pub(crate) fn space(&self) -> Option<GlyphId> {
        self.0.space
    }

    /// Whether the font maps `ch` to a glyph.
    pub fn covers(&self, ch: char) -> bool {
        self.coverage().contains(ch)
    }

    /// The horizontal advance of `glyph` at the instance, in design units.
    pub fn advance(&self, glyph: GlyphId) -> f32 {
        self.0
            .font
            .glyph_metrics()
            .h_advance(FontGlyphId::new(glyph.0))
    }

    // Whether `other` is a clone of this typeface.
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// The font at the typeface's instance, for a renderer that draws its
    /// color glyphs.
    #[cfg(feature = "color-glyphs")]
    pub fn font_model(&self) -> &Font {
        &self.0.font
    }

    // The font model at the typeface's instance.
    pub(crate) fn font(&self) -> &Font {
        &self.0.font
    }

    // Where `glyph` puts ink, in design units: from its `glyf` header for a
    // simple TrueType font, otherwise as the general loader measures it, with
    // the colors a glyph draws.
    pub(crate) fn glyph_extents(&self, glyph: GlyphId) -> Option<GlyphExtents<f32>> {
        let id = FontGlyphId::new(glyph.0);
        let draws_colors = cfg!(feature = "color-glyphs") && self.0.is_color;
        match self.glyf_tables() {
            Some(tables) if !draws_colors => simple_glyf::extents(&self.0.font, tables, id),
            _ => self.0.font.glyph_metrics().extents(id),
        }
    }

    // Which glyphs put ink past their advance or the font's lines.
    pub(crate) fn glyph_inks(&self) -> &GlyphInks {
        self.0.found.inks.get_or_init(|| GlyphInks::of(self))
    }

    // Where the font keeps its simple glyphs, found on first use; `None`
    // for a font the general loader draws.
    pub(crate) fn glyf_tables(&self) -> Option<&GlyfTables> {
        self.0
            .found
            .glyf
            .get_or_init(|| GlyfTables::of(&self.0.font))
            .as_ref()
    }

    // The axis positions that draw the typeface at `weight` and `style`: for
    // a variable font read without a declaration, its `wght`, `ital` and
    // `slnt` positions; none for a registered typeface, which its declaration
    // already instanced.
    pub(crate) fn axis_positions(
        &self,
        weight: FontWeight,
        style: FontStyle,
    ) -> SmallVec<[([u8; 4], f32); 3]> {
        declared_variations(&self.0.style_axes, weight, style)
    }
}

impl std::fmt::Debug for Typeface {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Typeface")
            .field("family_names", &self.0.families)
            .field("weight", &self.0.weight)
            .field("style", &self.0.style)
            .field("variations", &self.0.variations)
            .finish_non_exhaustive()
    }
}

/// What a typeface lacks for a text's weight and style that is drawn in its
/// place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Synthesis {
    /// A bold the typeface lacks.
    pub bold: bool,
    /// An italic the typeface lacks.
    pub italic: bool,
}

/// Where a font draws an underline and a line through its text, in design
/// units: Android's underline and strike-through metrics.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DecorationMetrics {
    /// How far below the baseline the top of an underline sits.
    pub underline_top: f32,
    /// How thick an underline is.
    pub underline_thickness: f32,
    /// How far below the baseline the top of a line through the text sits;
    /// negative above it.
    pub strike_through_top: f32,
    /// How thick a line through the text is.
    pub strike_through_thickness: f32,
}

/// A font's vertical line metrics, in design units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineMetrics {
    /// Height above the baseline.
    pub ascent: f32,
    /// Depth below the baseline, negative.
    pub descent: f32,
    /// Space between one line's bottom and the next line's top.
    pub line_gap: f32,
}

fn blob(bytes: FontBytes) -> Blob {
    match bytes {
        FontBytes::Static(bytes) | FontBytes::Mapped(bytes) => Blob::from(bytes),
        FontBytes::Owned(bytes) => Blob::from(bytes),
    }
}

// The normal track of `font`'s `trak` table, the tracking in ems at each
// point size it lists; empty for a font without one or with sizes out of
// order.
fn normal_track(font: &Font) -> Box<[(f32, f32)]> {
    let read = || {
        let trak = font.tables().trak().ok()?;
        let data = trak.horiz()?.ok()?;
        let offset_data = trak.offset_data();
        let normal = data
            .track_table()
            .iter()
            .find(|track| track.track() == Fixed::ZERO)?;
        let values = normal.per_size_values(offset_data, data.n_sizes())?;
        let sizes = data.size_table(offset_data)?;
        let em = f32::from(font.units_per_em());
        let mut points = Vec::with_capacity(sizes.len());
        for (size, value) in sizes.iter().zip(values) {
            let size = size.get().to_f32();
            if size <= 0.0 || points.last().is_some_and(|&(previous, _)| size <= previous) {
                return None;
            }
            points.push((size, f32::from(value.get()) / em));
        }
        Some(points.into_boxed_slice())
    };
    read().unwrap_or_default()
}

// The tables of `font`, the font `index` of its file, by tag. `None` for a font
// read table by table.
fn font_tables(font: &Font, index: u32) -> Option<FontRef<'_>> {
    let Source::Blob(bytes) = font.source() else {
        return None;
    };
    FontRef::from_index(bytes.as_ref(), index).ok()
}

// The model's tables expose no color tables, so this reads the table
// directory of the bytes.
fn is_color(font: &Font, index: u32) -> bool {
    font_tables(font, index).is_some_and(|font| {
        [*b"COLR", *b"CBDT", *b"sbix", *b"SVG "]
            .iter()
            .any(|tag| font.table_data(Tag::new(tag)).is_some())
    })
}

// Whether bit 3 of the flags of the `head` table is set. It counts for
// TrueType outlines alone, as FreeType reads it.
fn takes_whole_sizes(font: &Font) -> bool {
    let tables = font.tables();
    let head = (&tables).head();
    (&tables).glyf().is_ok()
        && head.is_ok_and(|head| head.flags().contains(Flags::FORCE_INTEGER_PPEM))
}

// The state every hash of this module starts from, the same each run, so a
// family key and a content hash stay put for the process's life.
const HASH_STATE: FixedState = FixedState::with_seed(0);

// The hashes of the fonts whose bytes live as long as the process. Each weight
// of a system font is a typeface of the same megabytes, which hash once.
static STATIC_FONT_HASHES: Mutex<Vec<(&'static [u8], u64)>> = Mutex::new(Vec::new());

// How much of a mapped font its hash reads: a hash of all of it would read a
// file of 20 MB from the disk for one character.
const MAPPED_HASH_BYTES: usize = 4096;

fn bytes_hash(bytes: &FontBytes) -> u64 {
    let font = match bytes {
        FontBytes::Owned(bytes) => return HASH_STATE.hash_one(bytes.as_slice()),
        FontBytes::Mapped(font) => {
            let head = &font[..font.len().min(MAPPED_HASH_BYTES)];
            return HASH_STATE.hash_one((font.len(), head));
        }
        FontBytes::Static(font) => *font,
    };
    let mut hashes = STATIC_FONT_HASHES
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some((_, hash)) = hashes.iter().find(|(known, _)| ptr::eq(*known, font)) {
        return *hash;
    }
    let hash = HASH_STATE.hash_one(font);
    hashes.push((font, hash));
    hash
}

// Hashes which font of its file a font is, and the axis positions it is
// instanced at, after the hash of the file's bytes.
fn content_hash(bytes_hash: u64, index: u32, variations: &[([u8; 4], f32)]) -> u64 {
    let mut state = HASH_STATE.build_hasher();
    bytes_hash.hash(&mut state);
    index.hash(&mut state);
    for (tag, value) in variations {
        tag.hash(&mut state);
        value.to_bits().hash(&mut state);
    }
    state.finish()
}

fn has_postscript_name(font: &Font, name: &str) -> bool {
    font.names()
        .get(NameId::POSTSCRIPT_NAME)
        .and_then(|found| found.iter().next())
        .is_some_and(|found| found.name().chars().eq(name.chars()))
}

fn family_names(font: &Font) -> Box<[String]> {
    let names = font.names();
    let mut families: Vec<String> = Vec::new();
    for id in [NameId::TYPOGRAPHIC_FAMILY_NAME, NameId::FAMILY_NAME] {
        let Some(name) = names.get(id) else {
            continue;
        };
        for localized in name.iter() {
            let value: String = localized.name().chars().collect();
            if !value.is_empty()
                && !families
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&value))
            {
                families.push(value);
            }
        }
    }
    families.into_boxed_slice()
}

// The positions a declared weight and style ask of the font's axes, clamped
// into each axis's range.
fn declared_variations(
    axes: &[StyleAxis],
    weight: FontWeight,
    style: FontStyle,
) -> SmallVec<[([u8; 4], f32); 3]> {
    const OBLIQUE_DEGREES: f32 = -12.0;
    axes.iter()
        .filter_map(|axis| {
            let requested = match &axis.tag {
                b"wght" => f32::from(weight.value()),
                b"ital" if style == FontStyle::Italic => 1.0,
                b"slnt" if style == FontStyle::Italic => OBLIQUE_DEGREES,
                _ => return None,
            };
            Some((axis.tag, requested.clamp(axis.min, axis.max)))
        })
        .collect()
}

// An axis a weight or style sets, with its range.
#[derive(Clone, Copy, Debug)]
struct StyleAxis {
    tag: [u8; 4],
    min: f32,
    max: f32,
}

// The `wght`, `ital` and `slnt` axes of `font`.
fn style_axes(font: &Font) -> SmallVec<[StyleAxis; 3]> {
    font.axes()
        .iter()
        .map(|axis| StyleAxis {
            tag: axis.tag().to_be_bytes(),
            min: axis.min_value(),
            max: axis.max_value(),
        })
        .filter(|axis| matches!(&axis.tag, b"wght" | b"ital" | b"slnt"))
        .collect()
}

fn space_glyph(font: &Font) -> Option<GlyphId> {
    font.charmap()
        .map_unicode(' ')
        .map(|glyph| GlyphId(glyph.to_u32()))
}
