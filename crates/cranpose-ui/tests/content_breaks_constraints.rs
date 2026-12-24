// Content that breaks the constraints that it was given, as a required size
// may. As in Compose, what stands around it counts the nearest size that keeps
// them, and the content stands centered on that size.

use std::{cell::Cell, rc::Rc, sync::Arc};

use cranpose_core::MutableState;
use cranpose_ui::{
    Box, BoxSpec, BoxWithConstraints, Color, Column, ColumnSpec, HeadlessRenderer, Layout,
    LayoutTree, Modifier, RenderOp, Row, RowSpec, Size,
    space::{Mat4, Material, Mesh, MeshSurface, Vec3},
};
use cranpose_ui_graphics::DrawPrimitive;
use cranpose_ui_layout::{
    AlignmentLines, Constraints, ConstraintsHold, LayoutModifierMeasureResult, Measurables,
    MeasurePolicy, MeasureResult, MeasureScope, VerticalAlignment,
};

use crate::{directional_layout::tagged, text_measured_layout_integration::layout_composition};

const VIEWPORT: Size = Size {
    width: 200.0,
    height: 100.0,
};

fn lay_out(content: impl FnMut() + 'static) -> LayoutTree {
    layout_composition(&mut cranpose_ui::run_test_composition(content), VIEWPORT)
}

fn rect(layout: &LayoutTree, tag: &str) -> (f32, f32, f32, f32) {
    let rect = tagged(layout.root(), tag).rect;
    (rect.x, rect.y, rect.width, rect.height)
}

fn tile(modifier: Modifier, tag: &'static str) {
    Box(modifier.content_description(tag), BoxSpec::default(), || {});
}

// A box of `modifier` with a tile at its top start.
fn holder(modifier: Modifier) {
    Box(
        modifier.content_description("holder"),
        BoxSpec::default(),
        || tile(Modifier::empty().size_points(8.0, 8.0), "content"),
    );
}

#[test]
fn a_sibling_follows_the_size_that_its_parent_allows() {
    let layout = lay_out(|| {
        Row(
            Modifier::empty().size_points(40.0, 30.0),
            RowSpec::default(),
            || {
                holder(Modifier::empty().required_width(60.0).height(10.0));
                tile(Modifier::empty().size_points(5.0, 5.0), "next");
            },
        );
    });
    assert_eq!(rect(&layout, "holder"), (-10.0, 0.0, 60.0, 10.0));
    assert_eq!(rect(&layout, "content"), (-10.0, 0.0, 8.0, 8.0));
    assert_eq!(rect(&layout, "next").0, 40.0);

    let layout = lay_out(|| {
        Column(
            Modifier::empty().size_points(40.0, 30.0),
            ColumnSpec::default(),
            || {
                holder(Modifier::empty().required_height(37.0).width(10.0));
                tile(Modifier::empty().size_points(5.0, 5.0), "next");
            },
        );
    });
    assert_eq!(
        rect(&layout, "holder"),
        (0.0, -3.0, 10.0, 37.0),
        "half of an odd length stands on a whole pixel, as Compose divides it"
    );
    assert_eq!(rect(&layout, "next").1, 30.0);
}

#[test]
fn a_box_with_constraints_that_breaks_its_own_is_centered_too() {
    for around in [Modifier::empty(), Modifier::empty().padding(0.0)] {
        let layout = lay_out(move || {
            let around = around.clone();
            Row(
                Modifier::empty().size_points(40.0, 30.0),
                RowSpec::default(),
                move || {
                    BoxWithConstraints(
                        around
                            .clone()
                            .required_size(Size::new(60.0, 10.0))
                            .content_description("holder"),
                        |_| tile(Modifier::empty().size_points(8.0, 8.0), "content"),
                    );
                    tile(Modifier::empty().size_points(5.0, 5.0), "next");
                },
            );
        });
        assert_eq!(rect(&layout, "content"), (-10.0, 0.0, 8.0, 8.0));
        assert_eq!(rect(&layout, "next").0, 40.0);
    }
}

// The transform of a mesh counts from the corner of the place that the node
// has in its scene. The picture on the mesh takes as many pixels as it needs.
#[test]
fn a_picture_on_a_mesh_starts_at_the_corner_of_its_place() {
    let on_mesh = |modifier: Modifier| {
        let plane = Arc::new(Mesh::plane());
        modifier.mesh_surface(move || MeshSurface {
            mesh: Arc::clone(&plane),
            transform: Mat4::scaling(Vec3::new(20.0, 10.0, 1.0)),
            material: Material::Unlit,
            casts_shadow: false,
            solid: true,
        })
    };
    let layout = lay_out(move || {
        Row(
            Modifier::empty().size_points(40.0, 30.0),
            RowSpec::default(),
            move || {
                let picture = Modifier::empty().required_size(Size::new(60.0, 50.0));
                holder(on_mesh(picture.clone()));
                BoxWithConstraints(on_mesh(picture).content_description("subcomposed"), |_| {});
                tile(Modifier::empty().size_points(5.0, 5.0), "next");
            },
        );
    });
    assert_eq!(rect(&layout, "holder"), (0.0, 0.0, 60.0, 50.0));
    assert_eq!(rect(&layout, "subcomposed"), (40.0, 0.0, 60.0, 50.0));
    assert_eq!(rect(&layout, "next").0, 40.0);
}

fn background_rect(layout: &LayoutTree) -> (f32, f32, f32, f32) {
    let scene = HeadlessRenderer::new().render(layout);
    let drawn = scene.operations().iter().find_map(|op| match op {
        RenderOp::Primitive {
            primitive: DrawPrimitive::Rect { rect, .. },
            ..
        } => Some(*rect),
        _ => None,
    });
    let rect = drawn.expect("the background draws");
    (rect.x, rect.y, rect.width, rect.height)
}

// The padding takes the room that the box allows, and the required size stands
// centered in it. A background draws where its own place in the chain stands.
#[test]
fn a_required_size_inside_a_padding_is_centered_in_it() {
    let required = Size::new(60.0, 30.0);
    let last = |modifier: Modifier| modifier.offset(0.0, 0.0);
    let chains: [fn(Modifier) -> Modifier; 2] = [|modifier| modifier, last];
    for chain in chains {
        // A draw asks the live node for its place, so the composition stays.
        let mut composition = cranpose_ui::run_test_composition(move || {
            Box(
                Modifier::empty().size_points(40.0, 20.0),
                BoxSpec::default(),
                move || {
                    holder(chain(
                        Modifier::empty()
                            .padding(5.0)
                            .required_size(required)
                            .background(Color::RED),
                    ));
                },
            );
        });
        let layout = layout_composition(&mut composition, VIEWPORT);
        assert_eq!(rect(&layout, "holder"), (0.0, 0.0, 40.0, 20.0));
        assert_eq!(rect(&layout, "content"), (-10.0, -5.0, 8.0, 8.0));
        assert_eq!(background_rect(&layout), (-10.0, -5.0, 60.0, 30.0));
    }
}

// Measures 60 by 30 under any constraints, with a baseline at 20.
#[derive(Clone, Copy, PartialEq)]
struct Stubborn;

impl MeasurePolicy for Stubborn {
    fn measure(&self, _: &dyn MeasureScope, _: Measurables<'_>, _: Constraints) -> MeasureResult {
        MeasureResult::new(Size::new(60.0, 30.0), Vec::new())
            .with_alignment_lines(AlignmentLines::new(Some(20.0), Some(20.0)))
    }

    fn measure_hold(
        &self,
        _: Measurables<'_>,
        constraints: Constraints,
        size: Size,
    ) -> Option<ConstraintsHold> {
        let hold = ConstraintsHold::sized(size.width, size.height);
        hold.contains(constraints).then_some(hold)
    }

    fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        60.0
    }

    fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
        60.0
    }

    fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        30.0
    }

    fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
        30.0
    }
}

#[test]
fn a_policy_that_breaks_its_constraints_is_centered() {
    let layout = lay_out(|| {
        Row(
            Modifier::empty().size_points(70.0, 20.0),
            RowSpec::default().vertical_alignment(VerticalAlignment::Top),
            || {
                Layout(
                    Modifier::empty()
                        .padding(2.0)
                        .align_by_baseline()
                        .content_description("holder"),
                    Stubborn,
                    || {},
                );
                Layout(
                    Modifier::empty()
                        .align_by_baseline()
                        .content_description("next"),
                    Stubborn,
                    || {},
                );
            },
        );
    });
    // The lines of both move with the content: 2 + (16 - 30) / 2 + 20 = 15
    // from the top of the padding, and (20 - 30) / 2 + 20 = 15 in the other.
    assert_eq!(rect(&layout, "holder"), (0.0, 0.0, 64.0, 20.0));
    assert_eq!(rect(&layout, "next"), (37.0, -5.0, 60.0, 30.0));
}

#[test]
fn content_smaller_than_the_least_size_is_centered() {
    let layout = lay_out(|| {
        Box(
            Modifier::empty().size_points(40.0, 20.0),
            BoxSpec::default().propagate_min_constraints(true),
            || holder(Modifier::empty().required_size(Size::new(20.0, 10.0))),
        );
    });
    assert_eq!(rect(&layout, "holder"), (10.0, 5.0, 20.0, 10.0));
}

// The width around the content goes from too small to large enough and back.
// Each layout stands as a fresh one does.
#[test]
fn the_content_moves_as_the_constraints_around_it_change() {
    fn screen(width: f32) {
        Row(
            Modifier::empty().size_points(width, 30.0),
            RowSpec::default(),
            || {
                holder(
                    Modifier::empty()
                        .padding(5.0)
                        .required_size(Size::new(60.0, 10.0)),
                );
                holder_of_a_stubborn_one();
                tile(Modifier::empty().size_points(5.0, 5.0), "next");
            },
        );
    }
    fn holder_of_a_stubborn_one() {
        Box(
            Modifier::empty().content_description("around"),
            BoxSpec::default(),
            || {
                Layout(
                    Modifier::empty().content_description("stubborn"),
                    Stubborn,
                    || {},
                );
                tile(
                    Modifier::empty().layout(|_, content, _| {
                        content.measure(Constraints::tight(20.0, 12.0));
                        LayoutModifierMeasureResult::with_size(Size::new(50.0, 12.0))
                    }),
                    "modified",
                );
            },
        );
    }

    let slot: Rc<Cell<Option<MutableState<f32>>>> = Rc::default();
    let states = Rc::clone(&slot);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let width = cranpose_core::rememberMutableStateOf(|| 40.0);
        states.set(Some(width));
        screen(width.get());
    });
    layout_composition(&mut composition, VIEWPORT);
    let width = slot.take().expect("the state");
    for next in [50.0, 90.0, 180.0, 120.0, 40.0] {
        width.set(next);
        while composition.process_invalid_scopes().expect("recompose") {}
        let layout = layout_composition(&mut composition, VIEWPORT);
        let fresh = lay_out(move || screen(next));
        for tag in [
            "holder", "content", "around", "stubborn", "modified", "next",
        ] {
            assert_eq!(
                rect(&layout, tag),
                rect(&fresh, tag),
                "{tag} in a width of {next}"
            );
        }
    }
}
