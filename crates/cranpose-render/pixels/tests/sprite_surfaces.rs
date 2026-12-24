//! A layer the sprite compositor's shapes cannot follow, as a turned draw
//! group, reaches it as a texture that holds the layer's pixels.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_common::{Renderer, render_contract::SharedRenderCase};
use cranpose_render_pixels::{
    PixelsRenderer,
    sprites::{SPRITE_FLOATS, SpriteFrame, SpriteKind, field},
};
use cranpose_ui::{Modifier, TextLayoutOptions, TextOverflow, TextStyle, TextWithOptions};

/// The alpha the texture sprites of `frame` put at device pixel `x`, `y`.
fn texture_alpha_at(frame: &SpriteFrame, x: f32, y: f32) -> Option<u8> {
    frame
        .sprites()
        .as_chunks::<SPRITE_FLOATS>()
        .0
        .iter()
        .filter(|sprite| sprite[field::KIND] == SpriteKind::Texture as u8 as f32)
        .find_map(|sprite| {
            let id = sprite[field::KIND + 1] as u32;
            let [left, top, width, height] = [0, 1, 2, 3].map(|at| sprite[field::GEOMETRY + at]);
            let inside = x >= left && x < left + width && y >= top && y < top + height;
            let upload = frame.uploads().iter().find(|upload| upload.id == id)?;
            inside.then(|| {
                let column = (x - left) as usize;
                let row = (y - top) as usize;
                upload.pixels[(row * upload.width as usize + column) * 4 + 3]
            })
        })
}

#[test]
fn a_turned_draw_group_reaches_the_sprite_compositor_as_a_texture() {
    let app_context = cranpose_ui::AppContext::new();
    let fixture = SharedRenderCase::DrawScopeGroups
        .fixtures()
        .pop()
        .expect("the draw groups case has a fixture");
    let mut renderer = PixelsRenderer::new();
    *renderer.scene_mut() = fixture.scene;
    let mut frame = SpriteFrame::default();
    app_context.enter(|| {
        renderer.compose_sprites(&mut frame, fixture.width, fixture.height, 1.0);
    });
    let upright = texture_alpha_at(&frame, 90.5, 8.5);
    assert!(
        upright.is_some_and(|alpha| alpha > 200),
        "the turned bar stands upright in a texture, got {upright:?}"
    );
    let across = texture_alpha_at(&frame, 68.5, 30.5);
    assert!(
        across.is_none_or(|alpha| alpha < 40),
        "the turned bar no longer lies across, got {across:?}"
    );
}

#[test]
fn texture_budget_evicts_unused_textures_without_waiting_retention_window() {
    let app_context = cranpose_ui::AppContext::new();
    let first = SharedRenderCase::DrawScopeGroups
        .fixtures()
        .pop()
        .expect("the draw groups case has a fixture");
    let second = SharedRenderCase::FilledPath
        .fixtures()
        .pop()
        .expect("the filled path case has a fixture");

    let mut renderer = PixelsRenderer::new();
    let mut frame = SpriteFrame::default();
    *renderer.scene_mut() = first.scene;
    app_context.enter(|| {
        renderer.compose_sprites(&mut frame, first.width, first.height, 1.0);
    });
    let first_bytes = frame.texture_bytes();
    let first_id = frame
        .uploads()
        .first()
        .expect("first fixture uploads a texture")
        .id;
    assert!(first_bytes > 0, "first fixture retains texture bytes");

    frame.set_texture_budget_bytes(first_bytes);
    assert_eq!(
        frame.texture_bytes(),
        first_bytes,
        "textures drawn in the current frame stay live under a tight budget"
    );

    *renderer.scene_mut() = second.scene;
    app_context.enter(|| {
        renderer.compose_sprites(&mut frame, second.width, second.height, 1.0);
    });
    let second_id = frame
        .uploads()
        .first()
        .expect("second fixture uploads a distinct texture")
        .id;
    assert!(
        frame.releases().contains(&first_id),
        "exceeding the sprite texture budget releases prior texture {first_id} immediately"
    );
    assert!(
        !frame.releases().contains(&second_id),
        "current-frame texture {second_id} stays live"
    );

    frame.set_texture_budget_bytes(0);
    *renderer.scene_mut() = cranpose_render_pixels::Scene::new();
    app_context.enter(|| {
        renderer.compose_sprites(&mut frame, second.width, second.height, 1.0);
    });
    assert!(
        frame.releases().contains(&second_id),
        "zero budget releases texture {second_id} on the next frame instead of holding it 60 frames"
    );
    assert_eq!(
        frame.texture_bytes(),
        0,
        "retained sprite texture bytes drop to zero after evicting unused entries"
    );
}

#[test]
fn tightening_budget_between_frames_reports_releases_on_next_compose() {
    let app_context = cranpose_ui::AppContext::new();
    let first = SharedRenderCase::DrawScopeGroups
        .fixtures()
        .pop()
        .expect("the draw groups case has a fixture");
    let second = SharedRenderCase::FilledPath
        .fixtures()
        .pop()
        .expect("the filled path case has a fixture");

    let mut renderer = PixelsRenderer::new();
    let mut frame = SpriteFrame::default();
    *renderer.scene_mut() = first.scene;
    app_context.enter(|| {
        renderer.compose_sprites(&mut frame, first.width, first.height, 1.0);
    });
    let first_id = frame
        .uploads()
        .first()
        .expect("first fixture uploads a texture")
        .id;
    let first_bytes = frame.texture_bytes();

    *renderer.scene_mut() = second.scene;
    app_context.enter(|| {
        renderer.compose_sprites(&mut frame, second.width, second.height, 1.0);
    });
    let second_id = frame
        .uploads()
        .first()
        .expect("second fixture uploads a texture")
        .id;
    let total_bytes = frame.texture_bytes();
    let second_bytes = total_bytes.saturating_sub(first_bytes);
    assert!(
        second_bytes > 0,
        "both fixtures stay retained before a texture budget is set"
    );

    frame.set_texture_budget_bytes(second_bytes);
    assert_eq!(
        frame.texture_bytes(),
        total_bytes,
        "setting a tighter budget defers eviction until the next compose"
    );

    app_context.enter(|| {
        renderer.compose_sprites(&mut frame, second.width, second.height, 1.0);
    });
    assert!(
        frame.releases().contains(&first_id),
        "next compose must emit evicted texture {first_id} so the compositor drops it"
    );
    assert!(
        !frame.releases().contains(&second_id),
        "texture {second_id} used by the current frame stays live"
    );
    assert_eq!(
        frame.texture_bytes(),
        second_bytes,
        "retained bytes match the current frame texture after deferred eviction"
    );
}

const LABEL: (u32, u32) = (120, 30);

/// The pixels of the one texture that `shell` uploads into `frame` for its
/// label.
fn uploaded_label(shell: &mut AppShell<PixelsRenderer>, frame: &mut SpriteFrame) -> Vec<u8> {
    shell.update();
    shell.primary().with_renderer(|renderer| {
        renderer.compose_sprites(frame, LABEL.0, LABEL.1, 1.0);
    });
    let [label] = frame.uploads() else {
        panic!("{} textures for the new glyphs", frame.uploads().len());
    };
    label.pixels.clone()
}

type Shown = Rc<Cell<Option<MutableState<TextOverflow>>>>;

/// A label wider than its room, cut as `overflow` says at first and as the
/// state in `shown` says from then on.
fn cut_label(overflow: TextOverflow, shown: &Shown) -> AppShell<PixelsRenderer> {
    let shown = Rc::clone(shown);
    AppShell::new_with_size(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || {
            let overflow = rememberMutableStateOf(|| overflow);
            shown.set(Some(overflow));
            TextWithOptions(
                "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
                Modifier::empty().width(100.0),
                TextStyle::default(),
                TextLayoutOptions {
                    overflow: overflow.value(),
                    max_lines: 1,
                    ..TextLayoutOptions::default()
                }
                .into(),
            );
        },
        LABEL,
        (LABEL.0 as f32, LABEL.1 as f32),
    )
}

#[test]
fn a_label_cut_at_its_other_end_reaches_the_sprite_compositor_with_the_glyphs_it_keeps() {
    let shown = Shown::default();
    let mut frame = SpriteFrame::default();
    let mut label = cut_label(TextOverflow::Ellipsis, &shown);
    let first = uploaded_label(&mut label, &mut frame);

    let overflow = shown.get().expect("the label composed");
    overflow.set(TextOverflow::StartEllipsis);
    let second = uploaded_label(&mut label, &mut frame);

    let mut composed = cut_label(TextOverflow::StartEllipsis, &Shown::default());
    assert_eq!(
        second,
        uploaded_label(&mut composed, &mut SpriteFrame::default())
    );
    assert_ne!(second, first, "both ends of the alphabet look alike");
}
