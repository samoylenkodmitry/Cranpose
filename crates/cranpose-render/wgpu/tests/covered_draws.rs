// What a later opaque rectangle covers costs no draw: everything below one that
// fills the page, and a shadow below a card.

use cranpose_core::debug_toggles::set_debug_toggle;
use cranpose_render_common::graph::RenderNode;
use cranpose_render_wgpu::RenderStatsSnapshot;
use cranpose_ui_graphics::{BlendMode, Brush, Color, DrawPrimitive, Rect, ShadowPrimitive};

use crate::{
    support,
    support::{
        ablated::{FRAME, GPU_STATS, rect},
        solid_rect,
    },
};

fn shadow(shape: Rect) -> RenderNode {
    support::draw_node(
        DrawPrimitive::Shadow(ShadowPrimitive::Drop {
            shape: Box::new(DrawPrimitive::Rect {
                rect: shape,
                brush: Brush::solid(Color(0.0, 0.0, 0.0, 0.5)),
                stroke: None,
            }),
            cutout: None,
            blur_radius: 4.0,
            blend_mode: BlendMode::SrcOver,
        }),
        None,
    )
}

// What a page of `children` draws once the caches hold what they keep of it.
fn draw(
    renderer: &mut support::LockedRenderer,
    scale: f32,
    children: Vec<RenderNode>,
) -> RenderStatsSnapshot {
    let graph = support::page_graph(FRAME, FRAME, children);
    for _ in 0..2 {
        support::capture_graph_with_scale(renderer, &graph, FRAME, FRAME, scale);
    }
    renderer.last_frame_stats().expect("stats")
}

fn with_stats(check: impl FnOnce(&mut support::LockedRenderer)) {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping (headless WGPU init failed): {err}");
            return;
        }
    };
    set_debug_toggle(GPU_STATS, Some("1"));
    check(&mut renderer);
    set_debug_toggle(GPU_STATS, None);
}

#[test]
fn a_rectangle_over_the_whole_page_leaves_out_every_draw_below_it() {
    with_stats(|renderer| {
        for scale in [1.0, 1.25, 2.0] {
            let side = FRAME as f32 / scale;
            let below = || {
                vec![
                    solid_rect(rect(0.0, 0.0, side, side), Color::RED),
                    solid_rect(rect(5.5, 5.5, 20.0, 20.0), Color(0.0, 1.0, 0.0, 0.5)),
                    shadow(rect(40.0, 40.0, 30.0, 30.0)),
                ]
            };
            let covered_by = |cover: Rect| {
                let mut nodes = below();
                nodes.push(solid_rect(cover, Color::BLUE));
                nodes
            };
            let whole = rect(0.0, 0.0, side, side);
            let alone = draw(renderer, scale, vec![solid_rect(whole, Color::BLUE)]);
            let covered = draw(renderer, scale, covered_by(whole));
            assert_eq!(
                (covered.draw_calls, covered.shape_fill_pixels),
                (alone.draw_calls, alone.shape_fill_pixels),
                "scale {scale}: the page draws the rectangle alone"
            );
            let short = draw(
                renderer,
                scale,
                covered_by(rect(0.0, 0.0, side, side - 8.0)),
            );
            assert!(
                short.draw_calls > alone.draw_calls,
                "scale {scale}: what shows beside a shorter rectangle is drawn"
            );
        }
    });
}

#[test]
fn a_card_leaves_out_the_shadow_that_it_covers() {
    with_stats(|renderer| {
        let page = |hidden: Option<RenderNode>, beside: Option<RenderNode>| {
            let whole = rect(0.0, 0.0, FRAME as f32, FRAME as f32);
            let card = solid_rect(rect(20.0, 20.0, 120.0, 70.0), Color::BLUE);
            std::iter::once(solid_rect(whole, Color::WHITE))
                .chain(hidden)
                .chain([card])
                .chain(beside)
                .collect()
        };
        let beside = || Some(shadow(rect(30.0, 130.0, 60.0, 30.0)));
        let below = Some(shadow(rect(50.0, 40.0, 50.0, 25.0)));
        let bare = draw(renderer, 1.0, page(None, None));
        let shown = draw(renderer, 1.0, page(None, beside()));
        let covered = draw(renderer, 1.0, page(below, beside()));
        assert!(
            shown.draw_calls > bare.draw_calls,
            "the shadow beside the card is drawn"
        );
        assert_eq!(
            covered.draw_calls, shown.draw_calls,
            "the shadow below the card costs nothing"
        );
    });
}
