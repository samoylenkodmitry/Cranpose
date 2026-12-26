use cranpose_core::RecordRef;
use cranpose_render_common::{
    graph::{
        LayerNode, PrimitiveEntry, PrimitiveNode, PrimitivePhase, ProjectiveTransform, RenderNode,
    },
    scene_store::{BLUR_PIXEL_SLACK, SceneStore},
};
use cranpose_ui_graphics::{Color, DrawPrimitive, Point, Rect, Size, whole};

use super::*;
use crate::collect::ShownArea;

fn reference_pixel(value: f32, most: u16) -> u16 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "reference formula clamps to 0..=most where most fits in u16"
    )]
    {
        value.clamp(0.0, f32::from(most)) as u16
    }
}

fn reference_pixel_box(
    rect: Rect,
    scale: f32,
    margin: f32,
    viewport: (u32, u32),
) -> Option<PixelBox> {
    let most = |pixels: u32| u16::try_from(pixels).unwrap_or(u16::MAX);
    let width = most(viewport.0);
    let height = most(viewport.1);
    let x0 = reference_pixel(whole::floor(rect.x * scale - margin), width);
    let y0 = reference_pixel(whole::floor(rect.y * scale - margin), height);
    let x1 = reference_pixel(whole::ceil((rect.x + rect.width) * scale + margin), width);
    let y1 = reference_pixel(whole::ceil((rect.y + rect.height) * scale + margin), height);
    (x0 < x1 && y0 < y1).then_some(PixelBox { x0, y0, x1, y1 })
}

#[test]
fn pixel_box_matches_whole_floor_ceil_across_float_edge_cases() {
    let edges = [
        f32::NAN,
        f32::NEG_INFINITY,
        f32::INFINITY,
        -1e10,
        -1.5,
        -0.5,
        -f32::MIN_POSITIVE,
        -0.0,
        0.0,
        f32::MIN_POSITIVE,
        0.5,
        0.999_999_94,
        1.0,
        1.000_000_1,
        42.999,
        65_534.0,
        65_534.996,
        65_535.0,
        8_388_607.5,
        8_388_608.0,
        1e10,
    ];
    let viewports = [(0, 0), (1, 1), (2, 3), (100, 80), (u32::MAX, u32::MAX)];
    let scales = [0.25_f32, 1.0, 1.5, 3.0];

    for viewport in viewports {
        for scale in scales {
            let setting = TargetSetting {
                viewport,
                root_scale: scale,
                clear: wgpu::Color::TRANSPARENT,
                debug_toggles: 0,
            };
            let grid = PixelGrid::of(setting);
            let margin = 2.0 + BLUR_PIXEL_SLACK * (1.0 - scale).max(0.0);
            for &x in &edges {
                for &w in &[0.0_f32, 0.25, 1.0, 15.7, 70_000.0, f32::NAN, f32::INFINITY] {
                    let rect = Rect {
                        x,
                        y: x * 0.5,
                        width: w,
                        height: w + 0.5,
                    };
                    assert_eq!(
                        PixelBox::of(rect, grid),
                        reference_pixel_box(rect, scale, margin, viewport),
                        "rect={rect:?} scale={scale} viewport={viewport:?}"
                    );
                }
            }
        }
    }
}

fn damage_rects(rects: &[DeviceRect]) -> DamageRects {
    let mut damage = DamageRects::EMPTY;
    for &rect in rects {
        damage.add(rect);
    }
    damage
}

#[test]
fn pixel_region_meets_handles_empty_single_and_disjoint_damage() {
    let mut region = PixelRegion::default();
    let probe = PixelBox::covering_device(DeviceRect {
        x: 50.0,
        y: 50.0,
        width: 20.0,
        height: 20.0,
    })
    .expect("probe pixel box is non-empty");
    assert!(!region.meets(probe), "empty region meets nothing");

    let single = damage_rects(&[DeviceRect {
        x: 40.0,
        y: 40.0,
        width: 20.0,
        height: 20.0,
    }]);
    region.fill_from_damage(&single);
    assert!(
        region.meets(probe),
        "overlapping box hits single-box region"
    );
    let miss = PixelBox::covering_device(DeviceRect {
        x: 60.0,
        y: 40.0,
        width: 10.0,
        height: 10.0,
    })
    .expect("miss pixel box is non-empty");
    assert!(
        !region.meets(miss),
        "touching boundary only does not count as overlap"
    );

    // Union of (0..10, 0..10) and (80..90, 80..90) overlaps `probe` (50..70),
    // but neither constituent box does.
    let disjoint = damage_rects(&[
        DeviceRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        },
        DeviceRect {
            x: 80.0,
            y: 80.0,
            width: 10.0,
            height: 10.0,
        },
    ]);
    region.fill_from_damage(&disjoint);
    assert!(
        !region.meets(probe),
        "union overlap alone must not report a hit when constituent boxes miss"
    );
    let hits_second = PixelBox::covering_device(DeviceRect {
        x: 85.0,
        y: 85.0,
        width: 10.0,
        height: 10.0,
    })
    .expect("second-box probe is non-empty");
    assert!(
        region.meets(hits_second),
        "second constituent box reports overlap"
    );
}

fn two_box_store() -> SceneStore {
    let box_node = |x: f32| {
        RenderNode::Layer(Box::new(LayerNode {
            size: Size::new(20.0, 20.0),
            transform_to_parent: ProjectiveTransform::translation(x, 0.0),
            children: vec![RenderNode::Primitive(PrimitiveEntry {
                phase: PrimitivePhase::BeforeChildren,
                node: PrimitiveNode::Draw(Box::new(
                    cranpose_render_common::graph::DrawPrimitiveNode {
                        primitive: DrawPrimitive::Rect {
                            rect: Rect {
                                x: 0.0,
                                y: 0.0,
                                width: 20.0,
                                height: 20.0,
                            },
                            brush: cranpose_ui_graphics::Brush::solid(Color::RED),
                            stroke: None,
                        },
                        clip: None,
                    },
                )),
            })],
            ..Default::default()
        }))
    };
    let mut store = SceneStore::from_layer(&LayerNode {
        size: Size::new(200.0, 200.0),
        children: vec![box_node(0.0), box_node(80.0)],
        ..Default::default()
    });
    store.refresh_reach();
    store
}

const TEST_SETTING: TargetSetting = TargetSetting {
    viewport: (200, 200),
    root_scale: 1.0,
    clear: wgpu::Color::BLACK,
    debug_toggles: 0,
};

fn same_box_shown(store: &SceneStore, layer: LayerRef<'_>, x: f32, width: f32) -> ShownRecord {
    ShownRecord::same_area(
        store.record_ref(layer.id()),
        ShownArea::Drawn(Rect {
            x,
            y: 0.0,
            width,
            height: 20.0,
        }),
        Some(Point::new(x, 0.0)),
    )
}

#[test]
fn target_state_grows_unsorted_rows_and_clears_rare_own() {
    let store = two_box_store();
    let root = store.root_layer().expect("store has root layer");
    let children: Vec<_> = root.children().collect();
    let mut target = TargetState::default();
    let mut pool = DamageRectsPool::producer();
    let mut damage = Damage::Full;
    target.begin(&store, TEST_SETTING, &mut pool);

    let mut shown = vec![
        ShownRecord::new(
            store.record_ref(children[0].id()),
            ShownArea::Drawn(Rect {
                x: 0.0,
                y: 0.0,
                width: 30.0,
                height: 30.0,
            }),
            ShownArea::Drawn(Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            }),
            Some(Point::new(0.0, 0.0)),
        ),
        same_box_shown(&store, children[1], 80.0, 20.0),
    ];
    target.end(&store, None, &shown, &mut damage, &mut pool);
    assert_eq!(
        target.rare_own.len(),
        1,
        "distinct own box stored in rare_own"
    );

    shown[0] = ShownRecord::same_area(
        store.record_ref(children[0].id()),
        ShownArea::Hidden,
        Some(Point::new(0.0, 0.0)),
    );
    target.begin(&store, TEST_SETTING, &mut pool);
    target.end(&store, None, &shown, &mut damage, &mut pool);
    assert!(
        target.rare_own.is_empty(),
        "switching to same_area removes stale rare_own entry"
    );
}

#[test]
fn cull_step_checks_marks_shown_box_and_stale_generation() {
    let store = two_box_store();
    let children: Vec<_> = store
        .root_layer()
        .expect("store has root layer")
        .children()
        .collect();
    let mut target = TargetState::default();
    let mut pool = DamageRectsPool::producer();
    let mut damage = Damage::Full;
    target.begin(&store, TEST_SETTING, &mut pool);
    let shown = [
        same_box_shown(&store, children[0], 0.0, 20.0),
        same_box_shown(&store, children[1], 80.0, 20.0),
    ];
    target.end(&store, None, &shown, &mut damage, &mut pool);

    let partial = damage_rects(&[DeviceRect {
        x: 85.0,
        y: 5.0,
        width: 10.0,
        height: 10.0,
    }]);
    target.begin(&store, TEST_SETTING, &mut pool);
    {
        let cull = target.cull(&store, &partial);
        assert!(cull.step(children[0]).is_none(), "unhit box is skipped");
        assert!(cull.step(children[1]).is_some(), "hit box is walked");
    }

    let stale_ref = RecordRef {
        id: children[1].id(),
        generation: store
            .record_ref(children[1].id())
            .generation
            .wrapping_add(1),
    };
    target.shown[children[1].id().index()].generation = stale_ref.generation;
    target.mark(children[0].id().index(), Visit::WalkAll);
    target.cull_region.fill_from_damage(&partial);
    let cull = Cull {
        region: &target.cull_region,
        shown: &target.shown,
        marks: &target.marks,
        stamp: target.stamp,
    };
    assert!(
        cull.step(children[0]).is_some_and(|sub| sub.is_none()),
        "WalkAll mark returns Some(None)"
    );
    assert!(
        cull.step(children[1]).is_some_and(|sub| sub.is_some()),
        "stale generation falls back to Some(Some(self))"
    );
}
