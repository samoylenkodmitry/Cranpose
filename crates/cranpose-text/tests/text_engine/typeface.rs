use cranpose_text::{
    FontFamily, FontFamilyResolver, FontHinting, FontStyle, FontSynthesis, FontWeight,
    GlyphOutline, OutlineSegment, OutlineTransform, ParagraphStyle, TextLayoutOptions, Typeface,
    TypefaceError,
};

use crate::{
    collection,
    fonts::{
        ARABIC, CAPRASIMO, DEJAVU, DEVANAGARI, DEVANAGARI_VF, MONASPACE_VF, NOTO_SANS_LATIN,
        NOTO_SANS_MERGED, ROBOTO, ROBOTO_BOLD, TEST_SPACE_KERNS, TEST_SUBSTITUTIONS, TWEMOJI,
        bytes, lay_out, typeface,
    },
};

fn registered(weight: FontWeight, variations: &[([u8; 4], f32)]) -> Typeface {
    Typeface::from_registered(
        &FontFamily::Named("Hindi".into()),
        weight,
        FontStyle::Normal,
        bytes(DEVANAGARI_VF),
        variations,
    )
    .expect("the Devanagari font reads")
}

#[test]
fn a_font_read_without_a_declaration_takes_its_own_names_weight_and_style() {
    let bold = typeface(ROBOTO_BOLD);

    assert_eq!(bold.family_names(), ["Roboto"]);
    assert_eq!(bold.weight(), FontWeight::BOLD);
    assert_eq!(bold.style(), FontStyle::Normal);
    assert_eq!(bold.registered_family(), None);
    assert!(bold.variations().is_empty());
}

#[test]
fn bytes_that_are_no_font_fail() {
    assert_eq!(
        Typeface::from_bytes(b"not a font".to_vec()).err(),
        Some(TypefaceError::InvalidFont)
    );
}

#[test]
fn a_font_of_a_collection_draws_as_it_does_alone() {
    const FONTS: [(&str, &str); 4] = [
        (ROBOTO, "AV To"),
        (TEST_SPACE_KERNS, "T A V L"),
        (DEVANAGARI, "क्षत्रिय"),
        (TWEMOJI, "🙂"),
    ];
    let file = collection::collection(FONTS.iter().map(|(path, _)| bytes(path)).collect());
    let in_collection = |index| Typeface::from_collection(file.clone(), index);
    let width = |face: &Typeface, text| {
        lay_out(
            &FontFamilyResolver::new([face.clone()]),
            text,
            &ParagraphStyle::default(),
            f32::INFINITY,
            TextLayoutOptions::default(),
        )
        .width()
    };
    let outlines = |face: &Typeface, text: &str| -> Vec<Vec<OutlineSegment>> {
        let hintings = [
            FontHinting::None,
            #[cfg(feature = "font-hinting")]
            FontHinting::Slight,
        ];
        text.chars()
            .filter_map(|ch| face.glyph(ch))
            .flat_map(|glyph| hintings.map(|hinting| (glyph, hinting)))
            .filter_map(|(glyph, hinting)| {
                let transform = OutlineTransform {
                    size: 17.0,
                    hinting,
                    ..OutlineTransform::default()
                };
                GlyphOutline::of(face, glyph, transform)
            })
            .map(|outline| outline.segments().collect())
            .collect()
    };

    let mut faces: Vec<Typeface> = Vec::new();
    let mut with_outlines = Vec::new();
    for (index, (path, text)) in (0..).zip(FONTS) {
        let (face, alone) = (in_collection(index).expect(path), typeface(path));
        assert_eq!(face.family_names(), alone.family_names(), "{path}");
        assert_eq!(face.is_color(), alone.is_color(), "{path}");
        assert_eq!(
            width(&face, text).to_bits(),
            width(&alone, text).to_bits(),
            "{path}"
        );
        let drawn = outlines(&face, text);
        assert_eq!(drawn, outlines(&alone, text), "{path}");
        if !drawn.is_empty() {
            with_outlines.push(path);
        }
        assert!(!faces.contains(&face), "{path} is a font of its own");
        faces.push(face);
    }
    // The glyphs of the kerning font are blank, and an emoji is made of layers.
    assert_eq!(with_outlines, [ROBOTO, DEVANAGARI]);
    assert_eq!(Typeface::from_bytes(file.clone()).as_ref(), Ok(&faces[0]));
    assert_eq!(in_collection(4).err(), Some(TypefaceError::InvalidFont));
}

#[test]
fn a_declared_weight_instances_the_weight_axis_within_its_range() {
    let regular = registered(FontWeight::NORMAL, &[]);
    let bold = registered(FontWeight::BOLD, &[]);
    let heaviest = registered(FontWeight::new(1000), &[]);
    let ka = regular.glyph('क').expect("the font has KA");

    assert_eq!(regular.variations(), [(*b"wght", 400.0)]);
    assert_eq!(bold.variations(), [(*b"wght", 700.0)]);
    assert_eq!(heaviest.variations(), [(*b"wght", 900.0)]);
    assert!(bold.advance(ka) > regular.advance(ka));
    assert_eq!(
        bold.registered_family(),
        Some(cranpose_text::FontFamilyKey::of(&FontFamily::Named(
            "Hindi".into()
        )))
    );
}

#[test]
fn an_explicit_variation_wins_over_the_declared_weight() {
    let declared = registered(FontWeight::BOLD, &[(*b"wght", 300.0)]);

    assert_eq!(declared.variations(), [(*b"wght", 300.0)]);
    assert_eq!(
        declared.content_hash(),
        registered(FontWeight::LIGHT, &[]).content_hash()
    );
}

#[test]
fn a_variation_the_font_cannot_take_fails() {
    for variation in [(*b"wdth", 100.0), (*b"wght", 950.0), (*b"wght", f32::NAN)] {
        let result = Typeface::from_registered(
            &FontFamily::Default,
            FontWeight::NORMAL,
            FontStyle::Normal,
            bytes(DEVANAGARI_VF),
            &[variation],
        );
        assert_eq!(
            result.err(),
            Some(TypefaceError::InvalidVariation { tag: variation.0 }),
            "{variation:?}"
        );
    }
}

#[test]
fn the_content_hash_tells_fonts_and_instances_apart() {
    assert_eq!(
        typeface(ROBOTO).content_hash(),
        typeface(ROBOTO).content_hash()
    );
    assert_ne!(
        typeface(ROBOTO).content_hash(),
        typeface(ROBOTO_BOLD).content_hash()
    );
    assert_ne!(
        registered(FontWeight::NORMAL, &[]).content_hash(),
        registered(FontWeight::BOLD, &[]).content_hash()
    );
    let owned = Typeface::from_bytes(bytes(ROBOTO).to_vec()).expect("the font loads from a copy");
    assert_eq!(typeface(ROBOTO).content_hash(), owned.content_hash());
}

#[test]
fn coverage_and_color_come_from_the_font() {
    let roboto = typeface(ROBOTO);
    let emoji = typeface(TWEMOJI);

    assert!(roboto.covers('A') && !roboto.covers('क') && !roboto.covers('😀'));
    assert!(emoji.covers('😀') && !emoji.covers('A'));
    assert!(emoji.is_color() && !roboto.is_color());
}

// Fails unless `face`, the font `name`, covers just the characters its charmap
// gives a glyph.
fn covers_its_charmap(name: &str, face: &Typeface) {
    // No font maps a character past the third plane but to its private use.
    for ch in '\0'..='\u{3FFFF}' {
        assert_eq!(face.covers(ch), face.glyph(ch).is_some(), "{name} {ch:?}");
    }
}

#[test]
fn a_font_covers_the_characters_it_has_glyphs_for() {
    for path in [
        // Fonts of the whole range, whose `cmap` lists groups of characters.
        ROBOTO,
        DEJAVU,
        MONASPACE_VF,
        TWEMOJI,
        NOTO_SANS_MERGED,
        // Fonts of the basic plane, whose `cmap` lists segments of it.
        ARABIC,
        CAPRASIMO,
        DEVANAGARI,
        NOTO_SANS_LATIN,
        TEST_SUBSTITUTIONS,
    ] {
        covers_its_charmap(path, &typeface(path));
    }
}

// The offset in the font `bytes` of the `cmap` subtable of `platform`.
fn cmap_subtable(bytes: &[u8], platform: (u16, u16)) -> usize {
    let short = |at: usize| usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]));
    let long = |at: usize| (short(at) << 16) | short(at + 2);
    let cmap = (0..short(4))
        .map(|table| 12 + 16 * table)
        .find(|&record| &bytes[record..record + 4] == b"cmap")
        .map(|record| long(record + 8))
        .expect("the font has a cmap");
    (0..short(cmap + 2))
        .map(|record| cmap + 4 + 8 * record)
        .find(|&record| {
            (short(record), short(record + 2)) == (platform.0.into(), platform.1.into())
        })
        .map(|record| cmap + long(record + 4))
        .expect("the cmap has the subtable")
}

#[test]
fn a_font_does_not_cover_the_characters_it_maps_to_the_missing_glyph() {
    // The groups of Roboto start 16 bytes into the subtable: a start, an end
    // and the first character's glyph, in four bytes each.
    let mut groups = bytes(ROBOTO);
    let group = cmap_subtable(&groups, (3, 10)) + 16 + 12;
    let first = u32::from_be_bytes([0, groups[group + 1], groups[group + 2], groups[group + 3]]);
    groups[group + 8..group + 12].fill(0);

    // The distances of the segments of the Latin Noto Sans follow the
    // characters each ends at, two bytes of padding and those each starts at.
    let mut segments = bytes(NOTO_SANS_LATIN);
    let table = cmap_subtable(&segments, (3, 1));
    let count = usize::from(u16::from_be_bytes([
        segments[table + 6],
        segments[table + 7],
    ]));
    let moved = u16::from(b'M').wrapping_neg().to_be_bytes();
    segments[table + 16 + 2 * count..table + 18 + 2 * count].copy_from_slice(&moved);

    let groups = Typeface::from_bytes(groups).expect("the patched Roboto reads");
    let segments = Typeface::from_bytes(segments).expect("the patched Noto Sans reads");
    assert!(!groups.covers(char::from_u32(first).expect("a character")));
    assert!(segments.covers('L') && !segments.covers('M') && segments.covers('N'));
    covers_its_charmap("groups", &groups);
    covers_its_charmap("segments", &segments);
}

#[test]
fn line_metrics_come_from_the_horizontal_header() {
    let metrics = typeface(ROBOTO).line_metrics();

    assert!(metrics.ascent > 0.0 && metrics.descent < 0.0 && metrics.line_gap >= 0.0);
    assert_eq!(typeface(ROBOTO).units_per_em(), 2048);
}

#[test]
fn bold_is_synthesized_from_semibold_up_for_a_face_lighter_than_semibold() {
    let regular = typeface(ROBOTO);
    let bold = typeface(ROBOTO_BOLD);
    let synthesis = |face: &Typeface, weight: u16, style: FontStyle, allowed: FontSynthesis| {
        face.synthesis(FontWeight(weight), style, allowed)
    };

    for weight in [400, 500, 599] {
        assert!(
            !synthesis(&regular, weight, FontStyle::Normal, FontSynthesis::All).bold,
            "{weight}"
        );
    }
    for weight in [600, 700, 900] {
        assert!(
            synthesis(&regular, weight, FontStyle::Normal, FontSynthesis::All).bold,
            "{weight}"
        );
    }
    assert!(!synthesis(&bold, 700, FontStyle::Normal, FontSynthesis::All).bold);
    assert!(!synthesis(&regular, 700, FontStyle::Normal, FontSynthesis::Style).bold);
    assert!(!synthesis(&regular, 700, FontStyle::Normal, FontSynthesis::None).bold);

    assert!(synthesis(&regular, 400, FontStyle::Italic, FontSynthesis::All).italic);
    assert!(!synthesis(&regular, 400, FontStyle::Italic, FontSynthesis::Weight).italic);
    assert!(!synthesis(&regular, 400, FontStyle::Normal, FontSynthesis::All).italic);
}
