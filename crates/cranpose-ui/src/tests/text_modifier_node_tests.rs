use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

use cranpose_foundation::ModifierNodeElement;

use super::*;
use crate::text::TextUnit;

fn hash_of(element: &TextModifierElement) -> u64 {
    let mut hasher = DefaultHasher::new();
    element.hash(&mut hasher);
    hasher.finish()
}

// Runs `test` in an app context of its own, on a thread of its own.
fn in_app<R: Send + 'static>(test: impl FnOnce() -> R + Send + 'static) -> R {
    std::thread::spawn(move || crate::AppContext::new().enter(test))
        .join()
        .expect("the test thread finishes")
}

fn text_node(text: &str, style: TextStyle, options: TextLayoutOptions) -> TextModifierNode {
    TextModifierNode::new(
        AnnotatedString::from(text),
        style,
        options,
        Density::new(1.0, 1.0),
    )
}

fn sized(font_size: f32) -> TextStyle {
    TextStyle {
        span_style: crate::text::SpanStyle {
            font_size: TextUnit::Sp(font_size),
            ..Default::default()
        },
        ..Default::default()
    }
}

// The text, left and right edge of each line of a layout.
type Lines = Vec<(String, f32, f32)>;

fn lines(layout: &PreparedTextLayout) -> Lines {
    let text = &layout.text.text();
    (0..layout.layout.line_count())
        .map(|line| {
            (
                text.get(layout.layout.line_start(line)..layout.layout.line_visible_end(line))
                    .unwrap_or_default()
                    .to_owned(),
                layout.layout.line_left(line),
                layout.layout.line_right(line),
            )
        })
        .collect()
}

#[test]
fn hash_matches_for_equal_elements() {
    let style = TextStyle {
        span_style: crate::text::SpanStyle {
            font_size: TextUnit::Sp(14.0),
            letter_spacing: TextUnit::Em(0.1),
            ..Default::default()
        },
        ..Default::default()
    };
    let options = TextLayoutOptions::default();
    let text = AnnotatedString::from("Hash me");
    let element_a =
        TextModifierElement::new(text.clone(), style.clone(), options, Density::new(1.0, 1.0));
    let element_b = TextModifierElement::new(text, style, options, Density::new(1.0, 1.0));

    assert_eq!(element_a, element_b);
    assert_eq!(hash_of(&element_a), hash_of(&element_b));
}

#[test]
fn a_measured_node_exposes_the_layout_it_measured() {
    let (measured, prepared) = in_app(|| {
        let node = text_node("reuse", TextStyle::default(), TextLayoutOptions::default());
        let measured = node
            .measure_cached_layout(
                None,
                node.flags(),
                TextBounds::between((0.0, 120.0)),
                HoldLookup::Skip,
            )
            .size;
        let prepared = node
            .measured_layout()
            .expect("measured node exposes its layout");
        (
            measured,
            (prepared.metrics().width, prepared.metrics().height),
        )
    });
    assert_eq!((measured.width, measured.height), prepared);
}

#[test]
fn new_fonts_lay_the_text_out_again() {
    let (first, second) = in_app(|| {
        let node = text_node("fonts", sized(10.0), TextLayoutOptions::default());
        let first = node.measure_text_content((0.0, 160.0));
        crate::text::set_text_fonts(cranpose_text::FontFamilyResolver::new([]));
        let second = node.measure_text_content((0.0, 160.0));
        (first.width, second.width)
    });
    assert_eq!(first, 30.0, "five characters of 0.6 em at 10 px");
    assert_ne!(second, first, "the text measures with the new fonts");
}

// The glyphs of each line of the layout `node` measured at `widths`, and
// where they draw.
fn glyphs(node: &TextModifierNode, widths: (f32, f32)) -> Vec<Vec<(u32, u32)>> {
    node.measure_cached_layout(
        None,
        node.flags(),
        TextBounds::between(widths),
        HoldLookup::Skip,
    );
    let prepared = node
        .measured_layout()
        .expect("a measured node has a layout");
    (0..prepared.layout.line_count())
        .map(|line| {
            prepared
                .layout
                .glyph_runs(line)
                .flat_map(|run| {
                    run.positions()
                        .map(|glyph| (glyph.id.0, glyph.x.to_bits()))
                        .collect::<Vec<_>>()
                })
                .collect()
        })
        .collect()
}

// Sets fonts that have the Cyrillic glyphs that Cranpose Test Mono lacks.
fn set_cyrillic_fonts() {
    let noto = include_bytes!("../../../cranpose-render/common/assets/NotoSansMerged.ttf");
    crate::text::set_text_fonts(cranpose_text::FontFamilyResolver::new(
        cranpose_text::Typeface::from_bytes(noto.as_slice()).ok(),
    ));
}

// The glyphs of a text of the new fonts at the last of `widths`, measured at
// each one in turn.
fn glyphs_after_new_fonts(
    widths: &'static [f32],
    first_width: Option<f32>,
) -> Vec<Vec<(u32, u32)>> {
    in_app(move || {
        let node = text_node("Шрифт fonts", sized(10.0), TextLayoutOptions::default());
        if let Some(width) = first_width {
            glyphs(&node, (0.0, width));
        }
        set_cyrillic_fonts();
        widths
            .iter()
            .map(|&width| glyphs(&node, (0.0, width)))
            .last()
            .unwrap_or_default()
    })
}

#[test]
fn a_text_laid_out_after_new_fonts_takes_their_glyphs() {
    assert_eq!(
        glyphs_after_new_fonts(&[40.0], Some(160.0)),
        glyphs_after_new_fonts(&[40.0], None)
    );
}

#[test]
fn a_width_measured_before_new_fonts_and_again_after_another_takes_their_glyphs() {
    assert_eq!(
        glyphs_after_new_fonts(&[40.0, 160.0], Some(160.0)),
        glyphs_after_new_fonts(&[160.0], None)
    );
}

#[test]
fn a_new_system_font_scale_lays_the_text_out_again() {
    let (first, second) = in_app(|| {
        let node = text_node("scale", sized(10.0), TextLayoutOptions::default());
        let first = node.measure_text_content((0.0, f32::INFINITY));
        crate::set_font_scale(1.5);
        let second = node.measure_text_content((0.0, f32::INFINITY));
        (first.height, second.height)
    });
    assert_eq!(first, 10.0);
    assert_eq!(second, 15.0);
}

#[test]
fn semantics_uses_source_text_for_scaled_overflow() {
    let node = TextModifierNode::new(
        AnnotatedString::from("Save Cranpose WebP"),
        TextStyle::default(),
        TextLayoutOptions {
            overflow: crate::text::TextOverflow::ScaleDown {
                min_font_size_sp: 9.0,
            },
            soft_wrap: false,
            max_lines: 1,
            min_lines: 1,
        },
        Density::new(1.0, 1.0),
    );
    let mut config = SemanticsConfiguration::default();

    node.merge_semantics(&mut config);

    assert_eq!(
        config.content_description.as_deref(),
        Some("Save Cranpose WebP")
    );
}

// The lines of `text` measured by one node at each of `widths` in turn, and
// of the text laid out afresh at each width.
fn lines_at(
    text: &'static str,
    options: TextLayoutOptions,
    widths: &'static [f32],
) -> Vec<(Lines, Lines)> {
    in_app(move || {
        let node = text_node(text, TextStyle::default(), options);
        widths
            .iter()
            .map(|width| {
                node.measure_cached_layout(
                    None,
                    node.flags(),
                    TextBounds::between((0.0, *width)),
                    HoldLookup::Skip,
                );
                let measured = node.measured_layout().expect("a measured layout");
                let fresh = in_app(move || {
                    let node = text_node(text, TextStyle::default(), options);
                    node.measure_cached_layout(
                        None,
                        node.flags(),
                        TextBounds::between((0.0, *width)),
                        HoldLookup::Skip,
                    );
                    lines(&node.measured_layout().expect("a measured layout"))
                });
                (lines(&measured), fresh)
            })
            .collect()
    })
}

#[test]
fn a_node_measured_at_one_width_after_another_lays_out_as_a_fresh_node() {
    // At 14 px a character is 8.4 wide: "cell 123" is 67.2.
    for (text, options, widths) in [
        (
            "cell 123",
            TextLayoutOptions::default(),
            &[50.0, 43.0, 60.0, 66.0, 80.0, 30.0, 200.0][..],
        ),
        (
            "alpha beta gamma delta",
            TextLayoutOptions {
                overflow: crate::text::TextOverflow::Ellipsis,
                max_lines: 1,
                ..TextLayoutOptions::default()
            },
            &[60.0, 59.0, 63.0, 66.5, 67.0, 58.0][..],
        ),
        (
            "label",
            TextLayoutOptions::default(),
            &[120.0, 200.0, 43.0, 30.0][..],
        ),
    ] {
        for (at, (measured, fresh)) in widths.iter().zip(lines_at(text, options, widths)) {
            assert_eq!(measured, fresh, "{text:?} at {at}");
        }
    }
}

#[test]
fn a_text_node_never_makes_its_subtree_modal_or_hidden() {
    use cranpose_foundation::SemanticsNode as _;
    let node = TextModifierNode::new(
        AnnotatedString::from("Label"),
        TextStyle::default(),
        TextLayoutOptions::default(),
        Density::new(1.0, 1.0),
    );
    assert_eq!(node.reach(), cranpose_foundation::SemanticsReach::default());
}

#[test]
fn an_update_to_an_equal_style_keeps_the_layout_and_a_new_style_lays_out_again() {
    let (equal, kept, differs, font_size) = in_app(|| {
        let text = AnnotatedString::from("cell 123");
        let element = |style: TextStyle| {
            TextModifierElement::new(
                text.clone(),
                style,
                TextLayoutOptions::default(),
                Density::new(1.0, 1.0),
            )
        };
        let first = element(TextStyle::default());
        let mut node = first.create();
        let layout = |node: &TextModifierNode| {
            node.measure_cached_layout(
                None,
                node.flags(),
                TextBounds::between((0.0, 200.0)),
                HoldLookup::Skip,
            );
            node.measured_layout().expect("a measured layout")
        };
        let before = layout(&node);
        let same = element(TextStyle::default());
        let equal = same == first;
        same.update(&mut node);
        let kept = Rc::ptr_eq(&before, &layout(&node));
        let restyled = element(sized(24.0));
        let differs = restyled != first;
        restyled.update(&mut node);
        let after = layout(&node);
        (
            equal,
            kept,
            differs,
            after.visual_style.span_style.font_size,
        )
    });
    assert!(equal, "elements of equal styles are equal");
    assert!(kept, "an equal style keeps the prepared layout");
    assert!(differs, "an element of another style differs");
    assert_eq!(
        font_size,
        TextUnit::Sp(24.0),
        "the new style lays the text out again"
    );
}

#[test]
fn a_text_changed_in_place_gives_no_hold_until_it_measures_unchanged() {
    let holds = in_app(|| {
        let element = |text: &str| {
            TextModifierElement::new(
                AnnotatedString::from(text),
                TextStyle::default(),
                TextLayoutOptions::default(),
                Density::new(1.0, 1.0),
            )
        };
        let mut node = element("12.50").create();
        let constraints = Constraints::loose(200.0, f32::INFINITY);
        let holds = |node: &TextModifierNode| {
            let size = node.pixel_size(
                node.measure_cached_layout(
                    None,
                    node.flags(),
                    TextBounds::between((0.0, 200.0)),
                    HoldLookup::Skip,
                )
                .size,
            );
            let wrapped = cranpose_ui_layout::WrappedHold { size, hold: None };
            node.measure_hold(1.0, constraints, size, wrapped).is_some()
        };
        let fresh = holds(&node);
        element("12.75").update(&mut node);
        let changed = holds(&node);
        let unchanged = holds(&node);
        (fresh, changed, unchanged)
    });
    assert_eq!(holds, (true, false, true));
}

// Words that wrap into more lines at 20 sp than 100 wide and 30 high hold.
const LONG_WORDS: &str = "Words that wrap into many more lines than the box has room for";

fn scaling_down() -> TextLayoutOptions {
    TextLayoutOptions {
        overflow: crate::text::TextOverflow::ScaleDown {
            min_font_size_sp: 1.0,
        },
        soft_wrap: true,
        max_lines: usize::MAX,
        min_lines: 1,
    }
}

fn height_at(node: &TextModifierNode, max_height: f32) -> f32 {
    let constraints = Constraints::loose(100.0, max_height);
    node.measure_cached_layout(
        None,
        node.flags(),
        node.bounds(constraints),
        HoldLookup::Skip,
    )
    .size
    .height
}

#[test]
fn a_text_that_scales_down_fits_the_height_it_is_given() {
    let (free, short, tall) = in_app(|| {
        let node = text_node(LONG_WORDS, sized(20.0), scaling_down());
        let free = height_at(&node, f32::INFINITY);
        let short = height_at(&node, 30.0);
        let tall = height_at(&node, 60.0);
        (free, short, tall)
    });
    assert!(free > 60.0, "unbounded, the text keeps its size: {free}");
    assert!(short <= 30.0, "the text fits 30: {short}");
    assert!(
        tall <= 60.0 && tall > short,
        "more room, larger: {tall} {short}"
    );
}

#[test]
fn a_text_that_scales_down_gives_no_hold_for_another_max_height() {
    let holds = in_app(|| {
        let node = text_node(LONG_WORDS, sized(20.0), scaling_down());
        let short = Constraints::loose(100.0, 30.0);
        let size = node.pixel_size(
            node.measure_cached_layout(None, node.flags(), node.bounds(short), HoldLookup::Skip)
                .size,
        );
        let wrapped = cranpose_ui_layout::WrappedHold { size, hold: None };
        let same = node.measure_hold(1.0, short, size, wrapped).is_some();
        let taller = Constraints::loose(100.0, 60.0);
        let other = node.measure_hold(1.0, taller, size, wrapped).is_some();
        (same, other)
    });
    assert_eq!(holds, (true, false));
}

#[test]
fn measured_layout_survives_intrinsics_source_update_and_large_max_lines() {
    let (before_w, after_intrinsics_w, after_update_w, max_lines_kept) = in_app(|| {
        let options = TextLayoutOptions {
            max_lines: 300,
            ..Default::default()
        };
        let mut node = text_node(LONG_WORDS, sized(16.0), options);
        let narrow = Constraints::loose(80.0, f32::INFINITY);
        node.measure_cached_layout(None, node.flags(), node.bounds(narrow), HoldLookup::Skip);
        let before = node
            .measured_layout()
            .expect("measured layout available after measure");
        let before_w = before.max_width();

        // Query intrinsics at unbounded width; the measured width must stay 80.0.
        let _size = node.measure_text_content((0.0, f32::INFINITY));
        let after_intrinsics = node
            .measured_layout()
            .expect("measured layout stays available after intrinsics");
        let after_intrinsics_w = after_intrinsics.max_width();

        // Update text source and confirm measured bounds survive cache clear.
        node.show(
            AnnotatedString::from("updated longer paragraph text that still wraps"),
            &sized(16.0).into(),
            options,
            Density::new(2.0, 1.0),
        );
        let after_update = node
            .measured_layout()
            .expect("measured layout re-prepares after source update");
        let after_update_w = after_update.max_width();
        (
            before_w,
            after_intrinsics_w,
            after_update_w,
            node.options().max_lines,
        )
    });
    assert_eq!(
        before_w, 80.0,
        "initial measured max_width matches constraints"
    );
    assert_eq!(
        after_intrinsics_w, 80.0,
        "intrinsics query must not clobber measured max_width"
    );
    assert_eq!(
        after_update_w, 80.0,
        "source update must preserve measured max_width"
    );
    assert_eq!(
        max_lines_kept, 300,
        "max_lines > 254 spills cleanly to rare"
    );
}

#[test]
fn rare_text_options_preserve_scale_down_and_transitions_across_updates() {
    let (scale_down_h, after_common_lines, after_rare_again) = in_app(|| {
        let scale_down_opts = TextLayoutOptions {
            overflow: crate::text::TextOverflow::ScaleDown {
                min_font_size_sp: 6.0,
            },
            max_lines: 300,
            min_lines: 1,
            soft_wrap: true,
        };
        let rare_opts = TextLayoutOptions {
            min_lines: 130,
            ..scale_down_opts
        };
        let mut node = text_node(LONG_WORDS, sized(16.0), scale_down_opts);
        let bounded = Constraints::loose(80.0, 40.0);
        let size = node
            .measure_cached_layout(None, node.flags(), node.bounds(bounded), HoldLookup::Skip)
            .size;
        let cached = node
            .measured_layout()
            .expect("measured layout cached for rare options");
        assert!(
            cached.size().height <= 40.0 + 1e-3,
            "ScaleDown fits within max_height"
        );
        assert_eq!(node.options().max_lines, 300, "rare max_lines kept");

        let common_opts = TextLayoutOptions {
            max_lines: 2,
            min_lines: 1,
            ..Default::default()
        };
        node.show(
            AnnotatedString::from("plain short"),
            &sized(16.0).into(),
            common_opts,
            Density::default(),
        );
        node.measure_cached_layout(
            None,
            node.flags(),
            node.bounds(Constraints::loose(200.0, 200.0)),
            HoldLookup::Skip,
        );
        let common_max = node.options().max_lines;

        node.show(
            AnnotatedString::from("back to rare"),
            &sized(16.0).into(),
            rare_opts,
            Density::new(1.5, 1.0),
        );
        (size.height, common_max, node.options())
    });
    assert!(
        scale_down_h <= 40.0 + 1e-3,
        "ScaleDown measured height stays within bound"
    );
    assert_eq!(after_common_lines, 2, "transition to common options works");
    assert_eq!(
        after_rare_again.max_lines, 300,
        "transition back to rare options preserves max_lines"
    );
    assert_eq!(
        after_rare_again.min_lines, 130,
        "transition back to rare options preserves min_lines"
    );
}
