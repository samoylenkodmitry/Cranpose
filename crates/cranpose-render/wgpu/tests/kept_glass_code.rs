use cranpose_ui_graphics::{LIQUID_GLASS_WGSL, RUNTIME_SHADER_PRELUDE_WGSL};

use crate::{
    glass_reference_shader::{FRAME_WIDTH, capture, variants},
    support,
};

// The glass with its `//#if` lines, as a page holds it.
fn marked_glass() -> String {
    let glass = LIQUID_GLASS_WGSL
        .strip_prefix(RUNTIME_SHADER_PRELUDE_WGSL)
        .expect("the prelude starts the glass");
    let marked = cranpose_gl_templates::wgsl_with_lines(RUNTIME_SHADER_PRELUDE_WGSL, &[glass]);
    format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}{}",
        marked.expect("the glass takes lines").concat()
    )
}

fn switches() -> Vec<&'static str> {
    let names = LIQUID_GLASS_WGSL.lines().filter_map(|line| {
        let (name, kind) = line.strip_prefix("override ")?.split_once(':')?;
        kind.trim().starts_with("bool").then_some(name)
    });
    names.collect()
}

// `text` with the values of `constants` in place of the defaults, because the
// glasses of the scene bring constants of their own.
fn set_constants(text: &str, constants: &[(&str, f64)]) -> String {
    let lines = text.lines().map(|line| {
        let declared = line.strip_prefix("override ").and_then(|rest| {
            let (name, rest) = rest.split_once(':')?;
            let kind = rest.split_once('=')?.0.trim();
            let (_, value) = constants.iter().find(|(given, _)| *given == name)?;
            Some(match kind {
                "bool" => format!("const {name}: bool = {};\n", *value != 0.0),
                _ => format!("const {name}: {kind} = {value};\n"),
            })
        });
        declared.unwrap_or_else(|| format!("{line}\n"))
    });
    lines.collect()
}

// Sets of constants in which any two switches are on and off together and
// apart, each with other modes.
fn constant_sets() -> Vec<Vec<(&'static str, f64)>> {
    let switches = switches();
    let bits = usize::BITS - switches.len().leading_zeros();
    let patterns = (0..bits).flat_map(|bit| [(bit, false), (bit, true)]);
    let sets = patterns.enumerate().map(|(index, (bit, flipped))| {
        let on = |place: usize| f64::from(u8::from(((place >> bit) & 1 == 1) != flipped));
        let mut constants: Vec<_> = switches
            .iter()
            .enumerate()
            .map(|(place, name)| (*name, on(place)))
            .collect();
        for (name, modes) in [
            ("GLASS_OPTICAL_STAGE", &[-1, 0, 1, 2, 3][..]),
            ("GLASS_REFRACTION_MODE", &[-1, 0, 1, 2]),
            ("GLASS_CONTENT_MASK_MODE", &[-1, 0, 1]),
            ("GLASS_KEY_FILL_MODE", &[-1, 0, 1]),
            ("GLASS_FACE_TONE_MODE", &[-1, 0, 1]),
            ("GLASS_LENS_MODE", &[-1, 0]),
        ] {
            constants.push((name, f64::from(modes[index % modes.len()])));
        }
        constants
    });
    sets.collect()
}

#[test]
fn the_code_that_the_constants_leave_draws_the_same_glass() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let marked = marked_glass();
    let mut colors = 0;
    for constants in constant_sets() {
        let kept = wgpu_hal::kept_wgsl(&marked, &constants).expect("the lines read constants");
        assert!(kept.len() < marked.len(), "{constants:?} rule out no code");
        let [whole, kept] = [LIQUID_GLASS_WGSL, &kept].map(|text| {
            capture(
                &mut renderer,
                &variants(&set_constants(text, &constants)),
                1.0,
            )
            .pixels
        });
        let differing = support::pixels_differing_beyond(FRAME_WIDTH, &whole, &kept, 1);
        assert!(
            differing.is_empty(),
            "{constants:?} leave code that draws another glass: {}",
            support::describe_differing(&differing)
        );
        colors = colors.max(support::distinct_colors(&whole));
    }
    assert!(colors > 64, "no glass has enough colors to prove anything");
}
