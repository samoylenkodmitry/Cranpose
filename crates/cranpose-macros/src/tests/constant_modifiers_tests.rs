use quote::{ToTokens, quote};

use super::*;

fn kept(mut block: syn::Block) -> String {
    keep_constant_modifiers(&quote!(::cranpose_core), &quote!(::cranpose_ui), &mut block);
    block.to_token_stream().to_string()
}

#[test]
fn a_chain_of_constants_is_kept_once() {
    let tokens = kept(syn::parse_quote!({
        Box(
            Modifier::empty()
                .fill_max_width()
                .height(16.0)
                .background(Color::from_rgb_u8(40, 44, 64))
                .padding(-2.0)
                .align(Alignment::CENTER)
                .rounded_corners(8.0),
            BoxSpec::default(),
            || {},
        );
    }));
    assert_eq!(
        tokens.matches("__kept_modifier").count(),
        1,
        "the whole chain is one kept value: {tokens}"
    );
}

#[test]
fn a_chain_that_reads_anything_else_is_built_each_time() {
    for block in [
        syn::parse_quote!({
            Box(Modifier::empty().height(height), BoxSpec::default(), || {});
        }),
        syn::parse_quote!({
            Box(
                Modifier::empty().height(self.height),
                BoxSpec::default(),
                || {},
            );
        }),
        syn::parse_quote!({
            Box(
                Modifier::empty().height(dp(16.0)),
                BoxSpec::default(),
                || {},
            );
        }),
        syn::parse_quote!({
            Box(
                Modifier::empty().padding_relative(1.0, 2.0, 3.0, 4.0),
                BoxSpec::default(),
                || {},
            );
        }),
        syn::parse_quote!({
            Box(
                Modifier::empty().clickable(|| {}),
                BoxSpec::default(),
                || {},
            );
        }),
        syn::parse_quote!({
            Box(base.height(16.0), BoxSpec::default(), || {});
        }),
        syn::parse_quote!({
            Box(Modifier::empty(), BoxSpec::default(), || {});
        }),
    ] {
        let tokens = kept(block);
        assert!(
            !tokens.contains("__kept_modifier"),
            "a variable, a call, an impure builder or no builder at all keeps \
             nothing: {tokens}"
        );
    }
}

#[test]
fn chains_inside_closures_are_kept_too() {
    let tokens = kept(syn::parse_quote!({
        Box(Modifier::empty(), BoxSpec::default(), move || {
            Box(Modifier::empty().height(16.0), BoxSpec::default(), || {});
        });
        let make = || Modifier::empty().height(4.0);
    }));
    assert_eq!(
        tokens.matches("__kept_modifier").count(),
        2,
        "the table of constants needs no composition, so a closure that runs \
         outside one keeps its chain too: {tokens}"
    );
}

#[test]
fn a_constant_tail_after_a_builder_reading_a_variable_is_kept_and_joined() {
    let tokens = kept(syn::parse_quote!({
        Box(
            Modifier::empty()
                .fill_max_width_fraction(progress)
                .height(16.0)
                .background(Color::from_rgb_u8(98, 160, 255))
                .rounded_corners(8.0),
            BoxSpec::default(),
            || {},
        );
    }));
    assert_eq!(
        tokens.matches("__kept_modifier").count(),
        1,
        "the tail is one kept value: {tokens}"
    );
    let head = tokens
        .find("fill_max_width_fraction (progress) . then (")
        .expect("the head joins the kept tail");
    let tail = tokens
        .find("height (16.0)")
        .expect("the tail's first builder");
    assert!(
        head < tail,
        "the tail is built from `Modifier::empty()` inside the kept value: {tokens}"
    );
}

#[test]
fn a_short_tail_or_a_head_of_other_calls_keeps_no_tail() {
    for block in [
        syn::parse_quote!({
            Box(
                Modifier::empty().height(height).padding(4.0),
                BoxSpec::default(),
                || {},
            );
        }),
        syn::parse_quote!({
            Box(
                base.height(height).padding(4.0).width(2.0),
                BoxSpec::default(),
                || {},
            );
        }),
        syn::parse_quote!({
            Box(
                Modifier::empty()
                    .clickable(on_click)
                    .padding(4.0)
                    .width(2.0),
                BoxSpec::default(),
                || {},
            );
        }),
    ] {
        let tokens = kept(block);
        assert!(
            !tokens.contains("__kept_modifier"),
            "one constant builder costs what joining a kept tail costs, and a \
             head of other calls may not be a modifier: {tokens}"
        );
    }
}

#[test]
fn each_kept_chain_takes_its_own_key() {
    let tokens = kept(syn::parse_quote!({
        let first = Modifier::empty().height(1.0);
        let second = Modifier::empty().height(2.0);
    }));
    assert!(
        tokens.contains("column ! () , 0u32") && tokens.contains("column ! () , 1u32"),
        "two kept chains at one source position get two keys: {tokens}"
    );
}

#[test]
fn plain_constant_prefix_of_dynamic_chain_is_not_kept() {
    for block in [
        syn::parse_quote!({
            Column(
                Modifier::empty()
                    .weight(1.0)
                    .background(Color::WHITE)
                    .rounded_corners(16.0 * s)
                    .padding(16.0 * s),
                ColumnSpec::default(),
                || {},
            );
        }),
        syn::parse_quote!({
            Row(
                Modifier::empty()
                    .fill_max_width()
                    .padding_horizontal(12.0 * s),
                RowSpec::default(),
                || {},
            );
        }),
        syn::parse_quote!({
            Box(
                Modifier::empty()
                    .fill_max_width()
                    .height(40.0)
                    .draw_behind(|_| {}),
                BoxSpec::default(),
                || {},
            );
        }),
    ] {
        let tokens = kept(block);
        assert!(
            !tokens.contains("__kept_modifier"),
            "plain prefix of a dynamic chain must not lift into a shared kept list: {tokens}"
        );
    }
}

#[test]
fn constant_chain_inside_dynamic_chain_argument_and_boxed_prefix_stay_kept() {
    let nested = kept(syn::parse_quote!({
        Box(
            Modifier::empty()
                .fill_max_width()
                .height(40.0)
                .draw_behind(|_| {
                    let _ = Modifier::empty().padding(4.0);
                }),
            BoxSpec::default(),
            || {},
        );
    }));
    assert_eq!(
        nested.matches("__kept_modifier").count(),
        1,
        "constant chain inside closure arg stays kept while plain outer prefix is not: {nested}"
    );

    let boxed_prefix = kept(syn::parse_quote!({
        Box(
            Modifier::empty()
                .wrap_content_size(Alignment::CENTER, false)
                .padding(p),
            BoxSpec::default(),
            || {},
        );
    }));
    assert_eq!(
        boxed_prefix.matches("__kept_modifier").count(),
        1,
        "boxed constant prefix stays kept to avoid re-allocating its Rc element: {boxed_prefix}"
    );

    let maybe_empty_then = kept(syn::parse_quote!({
        Box(
            Modifier::empty()
                .fill_max_width()
                .height(40.0)
                .then(maybe_extra),
            BoxSpec::default(),
            || {},
        );
    }));
    assert_eq!(
        maybe_empty_then.matches("__kept_modifier").count(),
        1,
        "multi-element prefix before `.then` stays kept when the suffix may be empty: {maybe_empty_then}"
    );

    let non_empty_after_then = kept(syn::parse_quote!({
        Box(
            Modifier::empty()
                .fill_max_width()
                .height(40.0)
                .then(maybe_extra)
                .padding(4.0),
            BoxSpec::default(),
            || {},
        );
    }));
    assert_eq!(
        non_empty_after_then.matches("__kept_modifier").count(),
        0,
        "plain prefix before `.then` followed by a builder is not kept: {non_empty_after_then}"
    );
}
