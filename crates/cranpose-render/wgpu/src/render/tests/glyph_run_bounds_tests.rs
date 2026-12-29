use super::*;
use crate::geometry::SegmentTransform;

// The bounds of glyphs, each at a place with its box's size, whose masks
// hold coverage in every pixel.
fn whole_ink(glyphs: &[([i32; 2], [u16; 2])]) -> GlyphRunBounds {
    let mut bounds = GlyphRunBounds::EMPTY;
    for &(at, [width, height]) in glyphs {
        if width > 0 && height > 0 {
            bounds.add_box(at, [at[0] + i32::from(width), at[1] + i32::from(height)]);
        }
    }
    bounds
}

fn viewport(width: u32, height: u32, transform: SegmentTransform) -> ViewportUniformParams {
    ViewportUniformParams {
        width,
        height,
        offset: [0.0; 2],
        transform,
        origin: [0.0; 2],
        depth_base: 0.0,
        viewport: None,
    }
}

fn at(x: f32, y: f32) -> Rect {
    Rect {
        x,
        y,
        width: 40.0,
        height: 20.0,
    }
}

// A line of glyphs, one of them rising above the others and one a space.
const LINE: [([i32; 2], [u16; 2]); 4] = [
    ([0, 4], [6, 8]),
    ([7, -2], [5, 14]),
    ([13, 4], [0, 0]),
    ([14, 5], [6, 7]),
];

#[test]
fn a_runs_bounds_are_the_box_its_glyphs_cover() {
    assert_eq!(
        whole_ink(&LINE),
        GlyphRunBounds {
            min: [0, -2],
            max: [20, 12],
        }
    );
}

#[test]
fn a_run_lies_within_a_viewport_only_while_every_glyph_does() {
    let bounds = whole_ink(&LINE);
    let view = viewport(100, 50, SegmentTransform::Identity);
    assert!(bounds.within_viewport(at(10.0, 10.0), None, view, 1.0));
    // The tall glyph reaches above the viewport's top.
    assert!(!bounds.within_viewport(at(10.0, 1.0), None, view, 1.0));
    // The last glyph reaches past its right edge.
    assert!(!bounds.within_viewport(at(81.0, 10.0), None, view, 1.0));
    // A clip cuts the run.
    let clip = Rect {
        x: 0.0,
        y: 0.0,
        width: 25.0,
        height: 50.0,
    };
    assert!(!bounds.within_viewport(at(10.0, 10.0), Some(clip), view, 1.0));
    // At twice the scale the viewport shows half as much of the scene, and
    // a raster rect sits at half its logical place.
    assert!(bounds.within_viewport(at(40.0, 20.0), None, view, 2.0));
    assert!(!bounds.within_viewport(at(81.0, 20.0), None, view, 2.0));
    assert!(!bounds.within_viewport(at(10.0, 10.0), None, view, 0.0));
}

#[test]
fn an_empty_run_never_skips_the_per_glyph_test() {
    let view = viewport(100, 50, SegmentTransform::Identity);
    assert!(!GlyphRunBounds::EMPTY.within_viewport(at(10.0, 10.0), None, view, 1.0));
}
