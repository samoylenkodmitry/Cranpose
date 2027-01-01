//! A page of very many quads looks as the same page drawn with few, also
//! where its render pass goes to the GPU in parts.

use cranpose_render_common::graph::{DrawRunNode, LayerNode, PrimitivePhase, RenderNode};
use cranpose_ui_graphics::{Brush, Color, DrawPrimitive, ImageBitmap, ImageSampling, Rect};

use crate::support::{self, LockedRenderer};

const WIDTH: u16 = 200;
const HEIGHT: u16 = 170;
const BAND: u16 = 50;
const STEP: u16 = 10;
const COLOURS: [Color; 3] = [
    Color(0.9, 0.2, 0.1, 0.5),
    Color(0.1, 0.8, 0.3, 0.5),
    Color(0.2, 0.3, 0.9, 0.5),
];

fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
    Rect {
        x: f32::from(x),
        y: f32::from(y),
        width: f32::from(width),
        height: f32::from(height),
    }
}

// Bands that lie over each other, each of quads `cell` pixels wide and one
// high, with a stripe of a picture over every band so that none of them can
// draw together with the next.
fn page(bands: u16, cell: u16) -> LayerNode {
    let stripe = ImageBitmap::from_rgba8(1, 1, vec![250, 240, 60, 90]).expect("one pixel");
    let children = (0..bands)
        .map(|band| {
            let brush = Brush::solid(COLOURS[usize::from(band) % COLOURS.len()]);
            let top = band * STEP;
            let mut primitives: Vec<_> = (top..top + BAND)
                .flat_map(|y| (0..WIDTH / cell).map(move |column| (column * cell, y)))
                .map(|(x, y)| DrawPrimitive::Rect {
                    rect: rect(x, y, cell, 1),
                    brush: brush.clone(),
                    stroke: None,
                })
                .collect();
            primitives.push(DrawPrimitive::Image {
                rect: rect(20 + band * 3, 0, 40, HEIGHT),
                image: stripe.clone(),
                alpha: 1.0,
                color_filter: None,
                sampling: ImageSampling::Nearest,
                src_rect: None,
            });
            RenderNode::DrawRun(DrawRunNode::new(PrimitivePhase::BeforeChildren, primitives))
        })
        .collect();
    support::page_graph(u32::from(WIDTH), u32::from(HEIGHT), children)
}

fn draw(renderer: &mut LockedRenderer, bands: u16, cell: u16) -> (Vec<u8>, u32) {
    let (width, height) = (u32::from(WIDTH), u32::from(HEIGHT));
    let frame = support::capture_graph(renderer, &page(bands, cell), width, height);
    let stats = renderer.last_frame_stats().expect("the frame's counters");
    (frame.pixels, stats.pass_count)
}

#[test]
fn a_page_of_very_many_quads_looks_as_one_of_few() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(error) => {
            eprintln!("skipping heavy pass test: headless WGPU init failed: {error}");
            return;
        }
    };
    for (bands, heavy) in [(9, false), (12, true)] {
        let (expected, few) = draw(&mut renderer, bands, WIDTH);
        let (drawn, many) = draw(&mut renderer, bands, 1);
        let differing = support::differing_pixels(u32::from(WIDTH), &expected, &drawn);
        assert!(
            differing.is_empty(),
            "{bands} bands: {}",
            support::describe_differing(&differing)
        );
        assert_eq!(
            many > few,
            heavy && support::renders_copy_free(),
            "{bands} bands took {many} passes against {few}"
        );
    }
}
