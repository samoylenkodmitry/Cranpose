use std::rc::Rc;

use cranpose_text::{
    AnnotatedString, BaselineShift, FontFamily, FontFeatureSettings, FontStyle, FontSynthesis,
    FontWeight, HashedPlainStr, Hyphens, LineBreak, LineHeightStyle, LocaleList, ParagraphStyle,
    PlatformParagraphStyle, PlatformSpanStyle, RenderString, Shadow, SpanStyle, TextAlign,
    TextDecoration, TextDirection, TextDrawStyle, TextGeometricTransform, TextIndent, TextMotion,
    TextStyle, TextUnit,
};
use cranpose_ui::{
    AppContext, LayoutBox, MemoryHeadroom, Modifier, Text, TextLayoutOptions, prepare_text_layout,
    set_memory_headroom,
};
use cranpose_ui_graphics::{Brush, Color};

use crate::text_measured_layout_integration::lay_out_in_column;

#[test]
fn full_layout_cache_keeps_hot_entries_during_one_shot_scan_and_admits_returning_texts() {
    let style = TextStyle::default();
    let options = TextLayoutOptions::default();
    let context = AppContext::new();
    context.enter(|| {
        set_memory_headroom(MemoryHeadroom::Ample);
        let hot: Vec<AnnotatedString> = (0..16)
            .map(|i| AnnotatedString::from(format!("H{i:03}")))
            .collect();
        let initial_hot: Vec<_> = hot
            .iter()
            .map(|text| prepare_text_layout(text, &style, options, None))
            .collect();
        // Touch hot texts a second time so they promote to `again`.
        for (text, first) in hot.iter().zip(&initial_hot) {
            let second = prepare_text_layout(text, &style, options, None);
            assert!(
                Rc::ptr_eq(first, &second),
                "hot text should hit immediately before cache fills"
            );
        }

        // Stream 1,500 one-shot unique texts (> 1,024 cache capacity).
        for index in 0..1_500 {
            let unique = AnnotatedString::from(format!("U{index:04}"));
            prepare_text_layout(&unique, &style, options, None);
        }

        // Every hot entry must survive the scan untouched.
        for (text, first) in hot.iter().zip(&initial_hot) {
            let after_scan = prepare_text_layout(text, &style, options, None);
            assert!(
                Rc::ptr_eq(first, &after_scan),
                "one-shot scan must not evict hot repeating text {:?}",
                text.text()
            );
        }

        // A new text seen while the cache is full is skipped on 1st sight,
        // admitted on 2nd sight, and hits the cache on 3rd sight.
        let returning = AnnotatedString::from("R999");
        let first = prepare_text_layout(&returning, &style, options, None);
        let second = prepare_text_layout(&returning, &style, options, None);
        assert!(
            !Rc::ptr_eq(&first, &second),
            "first sight while cache is full must not be admitted immediately"
        );
        let third = prepare_text_layout(&returning, &style, options, None);
        assert!(
            Rc::ptr_eq(&second, &third),
            "second sight while cache is full must admit the returning text"
        );
    });
}

#[test]
fn hashed_plain_str_matches_render_string_and_annotated_string() {
    for sample in [
        "",
        "0",
        "00042",
        "hello world",
        "long plain string past inline",
    ] {
        let hashed = HashedPlainStr::new(sample);
        let expected_render = RenderString::plain_str(sample);
        let hashed_render = RenderString::from_hashed_plain(hashed);
        assert_eq!(
            hashed.render_hash(),
            expected_render.render_hash(),
            "HashedPlainStr hash must match RenderString::plain_str for {sample:?}"
        );
        assert_eq!(
            hashed_render, expected_render,
            "RenderString::from_hashed_plain must match plain_str for {sample:?}"
        );
        assert_eq!(
            AnnotatedString::from_hashed_plain(hashed),
            AnnotatedString::from(sample),
            "AnnotatedString::from_hashed_plain must match From<&str> for {sample:?}"
        );
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
fn with_span(base: &TextStyle, edit: impl FnOnce(&mut SpanStyle)) -> TextStyle {
    let mut style = base.clone();
    edit(&mut style.span_style);
    style
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
fn with_paragraph(base: &TextStyle, edit: impl FnOnce(&mut ParagraphStyle)) -> TextStyle {
    let mut style = base.clone();
    edit(&mut style.paragraph_style);
    style
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
fn non_plain_span_cases(base: &TextStyle) -> Vec<(&'static str, TextStyle)> {
    vec![
        (
            "brush",
            with_span(base, |s| {
                s.brush = Some(Brush::Solid(Color(0.2, 0.4, 0.6, 1.0)));
            }),
        ),
        ("alpha", with_span(base, |s| s.alpha = Some(0.5))),
        (
            "font_synthesis",
            with_span(base, |s| s.font_synthesis = Some(FontSynthesis::None)),
        ),
        (
            "font_family",
            with_span(base, |s| s.font_family = Some(FontFamily::Monospace)),
        ),
        (
            "font_feature_settings",
            with_span(base, |s| {
                s.font_feature_settings = Some(FontFeatureSettings::new("tnum"));
            }),
        ),
        (
            "letter_spacing",
            with_span(base, |s| s.letter_spacing = TextUnit::Sp(1.0)),
        ),
        (
            "baseline_shift",
            with_span(base, |s| {
                s.baseline_shift = Some(BaselineShift::SUPERSCRIPT);
            }),
        ),
        (
            "text_geometric_transform",
            with_span(base, |s| {
                s.text_geometric_transform = Some(TextGeometricTransform::default());
            }),
        ),
        (
            "locale_list",
            with_span(base, |s| {
                s.locale_list = Some(LocaleList::from_language_tags("en-US"));
            }),
        ),
        (
            "background",
            with_span(base, |s| s.background = Some(Color(1.0, 0.0, 0.0, 1.0))),
        ),
        (
            "text_decoration",
            with_span(base, |s| {
                s.text_decoration = Some(TextDecoration::UNDERLINE);
            }),
        ),
        (
            "shadow",
            with_span(base, |s| s.shadow = Some(Shadow::default())),
        ),
        (
            "span.platform_style",
            with_span(base, |s| s.platform_style = Some(PlatformSpanStyle)),
        ),
        (
            "draw_style",
            with_span(base, |s| {
                s.draw_style = Some(TextDrawStyle::Stroke { width: 1.0 });
            }),
        ),
    ]
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
fn non_plain_paragraph_cases(base: &TextStyle) -> Vec<(&'static str, TextStyle)> {
    vec![
        (
            "text_direction",
            with_paragraph(base, |p| p.text_direction = TextDirection::Rtl),
        ),
        (
            "text_indent",
            with_paragraph(base, |p| p.text_indent = Some(TextIndent::default())),
        ),
        (
            "paragraph.platform_style",
            with_paragraph(base, |p| {
                p.platform_style = Some(PlatformParagraphStyle::default());
            }),
        ),
        (
            "line_height_style",
            with_paragraph(base, |p| {
                p.line_height_style = Some(LineHeightStyle::default());
            }),
        ),
        (
            "line_break",
            with_paragraph(base, |p| p.line_break = LineBreak::HEADING),
        ),
        (
            "hyphens",
            with_paragraph(base, |p| p.hyphens = Hyphens::Auto),
        ),
        (
            "text_motion",
            with_paragraph(base, |p| p.text_motion = Some(TextMotion::Animated)),
        ),
    ]
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
fn composed_text_style(style: TextStyle) -> TextStyle {
    fn find_text_style(node: &LayoutBox) -> Option<TextStyle> {
        if let Some(style) = node.node_data.modifier_slices().text_style() {
            return Some((*style).clone());
        }
        node.children.iter().find_map(find_text_style)
    }
    lay_out_in_column(
        move || {
            Text("probe", Modifier::empty(), style.clone());
        },
        |tree| find_text_style(tree.root()).expect("composed text node has style"),
    )
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
#[test]
fn plain_text_style_key_rejects_every_non_plain_field_and_prevents_style_aliasing() {
    let base = TextStyle {
        span_style: SpanStyle {
            color: Some(Color(0.2, 0.4, 0.6, 1.0)),
            font_size: TextUnit::Sp(12.0),
            font_weight: Some(FontWeight::BOLD),
            font_style: Some(FontStyle::Italic),
            ..SpanStyle::default()
        },
        paragraph_style: ParagraphStyle {
            line_height: TextUnit::Em(1.4),
            text_align: TextAlign::Center,
            ..ParagraphStyle::default()
        },
    };
    assert!(
        base.plain_key().is_some(),
        "style with only plain fields should produce a PlainTextStyleKey"
    );
    assert_eq!(
        composed_text_style(base.clone()),
        base,
        "composed plain base style must round-trip intact"
    );

    let cases = non_plain_span_cases(&base)
        .into_iter()
        .chain(non_plain_paragraph_cases(&base));
    for (field, variant) in cases {
        assert!(
            variant.plain_key().is_none(),
            "non-plain field {field} must produce None from plain_key()"
        );
        let composed = composed_text_style(variant.clone());
        assert_eq!(
            composed, variant,
            "shared_text_style must preserve non-plain field {field} instead of aliasing base"
        );
        assert_ne!(
            composed, base,
            "non-plain variant {field} must differ from base style"
        );
    }
}
