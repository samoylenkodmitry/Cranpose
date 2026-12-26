use cranpose_core::RecordRef;
use cranpose_render_common::{
    graph::{
        LayerNode, PrimitiveEntry, PrimitiveNode, PrimitivePhase, ProjectiveTransform, RenderNode,
    },
    scene_store::{BLUR_PIXEL_SLACK, SceneStore},
};
use cranpose_ui_graphics::{Color, DrawPrimitive, Point, Rect, Size, whole};

use super::{pixel_box::PixelBox, *};
use crate::collect::{ShownArea, ShownRecord};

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
    target.end(
        &store,
        None,
        ShownWrite::Buffered(&shown),
        &mut damage,
        &mut pool,
    );
    assert_eq!(
        target.shown.rare_own.len(),
        1,
        "distinct own box stored in rare_own"
    );

    shown[0] = ShownRecord::same_area(
        store.record_ref(children[0].id()),
        ShownArea::Hidden,
        Some(Point::new(0.0, 0.0)),
    );
    target.begin(&store, TEST_SETTING, &mut pool);
    target.end(
        &store,
        None,
        ShownWrite::Buffered(&shown),
        &mut damage,
        &mut pool,
    );
    assert!(
        target.shown.rare_own.is_empty(),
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
    target.end(
        &store,
        None,
        ShownWrite::Buffered(&shown),
        &mut damage,
        &mut pool,
    );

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
    target.shown.rows[children[1].id().index()].generation = stale_ref.generation;
    target.mark(children[0].id().index(), Visit::WalkAll);
    target.cull_region.fill_from_damage(&partial);
    let cull = Cull {
        region: &target.cull_region,
        shown: &target.shown.rows,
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

#[derive(Clone, Copy)]
struct ParitySceneSpec {
    inline_x: f32,
    hide_distinct: bool,
    include_removed_gap: bool,
}

fn rect_draw_node(width: f32, height: f32, color: Color) -> RenderNode {
    RenderNode::Primitive(PrimitiveEntry {
        phase: PrimitivePhase::BeforeChildren,
        node: PrimitiveNode::Draw(Box::new(cranpose_render_common::graph::DrawPrimitiveNode {
            primitive: DrawPrimitive::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width,
                    height,
                },
                brush: cranpose_ui_graphics::Brush::solid(color),
                stroke: None,
            },
            clip: None,
        })),
    })
}

fn parity_layer_tree(spec: ParitySceneSpec) -> LayerNode {
    let distinct_alpha = if spec.hide_distinct { 0.0 } else { 1.0 };
    let mut children = vec![
        RenderNode::Inline(Box::new(cranpose_render_common::graph::InlineNode {
            node_id: cranpose_core::NodeId(10),
            origin: Point::new(spec.inline_x, 12.0),
            size: Size::new(24.0, 24.0),
            motion_context_animated: false,
            content: vec![rect_draw_node(24.0, 24.0, Color::RED)],
        })),
        RenderNode::Layer(Box::new(LayerNode {
            node_id: Some(cranpose_core::NodeId(20)),
            size: Size::new(140.0, 80.0),
            transform_to_parent: ProjectiveTransform::translation(200.0, 10.0),
            graphics_layer: cranpose_ui_graphics::GraphicsLayer {
                alpha: distinct_alpha,
                ..Default::default()
            }
            .into(),
            children: vec![
                rect_draw_node(20.0, 20.0, Color::GREEN),
                RenderNode::Layer(Box::new(LayerNode {
                    node_id: Some(cranpose_core::NodeId(21)),
                    size: Size::new(30.0, 30.0),
                    transform_to_parent: ProjectiveTransform::translation(90.0, 30.0),
                    children: vec![rect_draw_node(30.0, 30.0, Color::BLUE)],
                    ..Default::default()
                })),
            ],
            ..Default::default()
        })),
    ];
    if spec.include_removed_gap {
        children.push(RenderNode::Layer(Box::new(LayerNode {
            node_id: Some(cranpose_core::NodeId(25)),
            size: Size::new(18.0, 18.0),
            transform_to_parent: ProjectiveTransform::translation(160.0, 10.0),
            children: vec![rect_draw_node(18.0, 18.0, Color::WHITE)],
            ..Default::default()
        })));
    }
    children.push(RenderNode::Layer(Box::new(LayerNode {
        node_id: Some(cranpose_core::NodeId(30)),
        size: Size::new(40.0, 40.0),
        transform_to_parent: ProjectiveTransform::translation(20.0, 120.0),
        graphics_layer: cranpose_ui_graphics::GraphicsLayer {
            compositing_strategy: cranpose_ui_graphics::CompositingStrategy::Offscreen,
            ..Default::default()
        }
        .into(),
        children: vec![
            rect_draw_node(40.0, 40.0, Color::rgba(1.0, 1.0, 0.0, 1.0)),
            RenderNode::Layer(Box::new(LayerNode {
                node_id: Some(cranpose_core::NodeId(31)),
                size: Size::new(16.0, 16.0),
                transform_to_parent: ProjectiveTransform::translation(8.0, 8.0),
                children: vec![rect_draw_node(16.0, 16.0, Color::rgba(0.0, 1.0, 1.0, 1.0))],
                ..Default::default()
            })),
        ],
        ..Default::default()
    })));
    LayerNode {
        node_id: Some(cranpose_core::NodeId(1)),
        size: Size::new(800.0, 600.0),
        children,
        ..Default::default()
    }
}

fn step_direct_and_buffered(
    stores: (&mut SceneStore, &mut SceneStore),
    targets: (&mut TargetState, &mut TargetState),
    setting: TargetSetting,
    pool: &mut DamageRectsPool,
    motions: (
        &mut crate::collect::LayerMotion,
        &mut crate::collect::LayerMotion,
    ),
) -> (Damage, Damage) {
    targets.0.begin(stores.0, setting, pool);
    stores.0.follow(targets.0.followed());
    stores.0.refresh_reach();
    targets.1.begin(stores.1, setting, pool);
    stores.1.follow(targets.1.followed());
    stores.1.refresh_reach();

    let mut scenes_direct = crate::scenes::FrameScenes::default();
    let (_, writer) = targets.0.direct_walk_parts(stores.0);
    let mut direct_sink = crate::collect::ShownSink::Direct(writer);
    let root_direct = crate::collect::collect_root(
        stores.0.root_layer().expect("direct store has root"),
        (stores.0.update(), Some(&mut direct_sink)),
        (None, None),
        motions.0,
        setting.root_scale,
        &mut scenes_direct,
    );
    let mut damage_direct = Damage::Full;
    targets.0.end(
        stores.0,
        Some(scenes_direct.view(root_direct)),
        ShownWrite::Direct,
        &mut damage_direct,
        pool,
    );

    let mut scenes_buffered = crate::scenes::FrameScenes::default();
    let mut buf = Vec::new();
    let mut buffered_sink = crate::collect::ShownSink::Buffered(&mut buf);
    let root_buffered = crate::collect::collect_root(
        stores.1.root_layer().expect("buffered store has root"),
        (stores.1.update(), Some(&mut buffered_sink)),
        (None, None),
        motions.1,
        setting.root_scale,
        &mut scenes_buffered,
    );
    let mut damage_buffered = Damage::Full;
    targets.1.end(
        stores.1,
        Some(scenes_buffered.view(root_buffered)),
        ShownWrite::Buffered(&buf),
        &mut damage_buffered,
        pool,
    );
    (damage_direct, damage_buffered)
}

fn assert_shown_tables_match(direct: &TargetState, buffered: &TargetState) {
    assert_eq!(direct.shown.rows.len(), buffered.shown.rows.len());
    for (row, (d, b)) in direct
        .shown
        .rows
        .iter()
        .zip(buffered.shown.rows.iter())
        .enumerate()
    {
        assert_eq!(d.generation, b.generation, "row {row} generation mismatch");
        assert_eq!(d.area(), b.area(), "row {row} area mismatch");
        assert_eq!(
            d.own(row, &direct.shown.rare_own),
            b.own(row, &buffered.shown.rare_own),
            "row {row} own area mismatch"
        );
        assert_eq!(d.origin(), b.origin(), "row {row} origin mismatch");
    }
    assert_eq!(direct.shown.rare_own, buffered.shown.rare_own);
}

fn assert_damage_matches(direct: &Damage, buffered: &Damage) {
    match (direct, buffered) {
        (Damage::Full, Damage::Full) | (Damage::Skipped, Damage::Skipped) => {}
        (Damage::Part(a), Damage::Part(b)) => assert_eq!(a.as_slice(), b.as_slice()),
        _ => panic!("damage kind mismatch: direct={direct:?} buffered={buffered:?}"),
    }
}

fn assert_parity_step(
    stores: (&mut SceneStore, &mut SceneStore),
    targets: (&mut TargetState, &mut TargetState),
    setting: TargetSetting,
    pool: &mut DamageRectsPool,
    motions: (
        &mut crate::collect::LayerMotion,
        &mut crate::collect::LayerMotion,
    ),
) {
    let (damage_direct, damage_buffered) = step_direct_and_buffered(
        stores,
        (&mut *targets.0, &mut *targets.1),
        setting,
        pool,
        motions,
    );
    assert_damage_matches(&damage_direct, &damage_buffered);
    assert_shown_tables_match(targets.0, targets.1);
}

#[test]
fn direct_shown_walk_matches_buffered_across_updates_resizes_and_clears() {
    let initial = parity_layer_tree(ParitySceneSpec {
        inline_x: 10.0,
        hide_distinct: false,
        include_removed_gap: true,
    });
    let mut direct_store = SceneStore::from_layer(&initial);
    let mut buffered_store = SceneStore::from_layer(&initial);
    let without_gap = parity_layer_tree(ParitySceneSpec {
        inline_x: 10.0,
        hide_distinct: false,
        include_removed_gap: false,
    });
    direct_store.describe(&without_gap);
    buffered_store.describe(&without_gap);
    assert!(direct_store.record_count() < direct_store.record_slots());

    let mut target_direct = TargetState::default();
    let mut target_buffered = TargetState::default();
    let mut pool = DamageRectsPool::producer();
    let (mut motion_d, mut motion_b) = (
        crate::collect::LayerMotion::default(),
        crate::collect::LayerMotion::default(),
    );
    let s800 = TargetSetting {
        viewport: (800, 600),
        ..TEST_SETTING
    };
    let s1024 = TargetSetting {
        viewport: (1024, 768),
        ..TEST_SETTING
    };

    assert_parity_step(
        (&mut direct_store, &mut buffered_store),
        (&mut target_direct, &mut target_buffered),
        s800,
        &mut pool,
        (&mut motion_d, &mut motion_b),
    );
    assert_eq!(target_direct.shown.rare_own.len(), 1);

    assert_parity_step(
        (&mut direct_store, &mut buffered_store),
        (&mut target_direct, &mut target_buffered),
        s1024,
        &mut pool,
        (&mut motion_d, &mut motion_b),
    );

    let updated = parity_layer_tree(ParitySceneSpec {
        inline_x: 60.0,
        hide_distinct: true,
        include_removed_gap: false,
    });
    direct_store.describe(&updated);
    buffered_store.describe(&updated);
    assert_parity_step(
        (&mut direct_store, &mut buffered_store),
        (&mut target_direct, &mut target_buffered),
        s1024,
        &mut pool,
        (&mut motion_d, &mut motion_b),
    );
    assert!(target_direct.shown.rare_own.is_empty());

    let probe = damage_rects(&[DeviceRect {
        x: 55.0,
        y: 12.0,
        width: 30.0,
        height: 24.0,
    }]);
    target_direct.begin(&direct_store, s1024, &mut pool);
    target_buffered.begin(&buffered_store, s1024, &mut pool);
    {
        let (cull_d, cull_b) = (
            target_direct.cull(&direct_store, &probe),
            target_buffered.cull(&buffered_store, &probe),
        );
        for (ld, lb) in direct_store
            .root_layer()
            .expect("root")
            .children()
            .zip(buffered_store.root_layer().expect("root").children())
        {
            assert_eq!(cull_d.step(ld).is_some(), cull_b.step(lb).is_some());
        }
    }

    direct_store.clear();
    buffered_store.clear();
    let small = LayerNode {
        size: Size::new(200.0, 200.0),
        children: vec![rect_draw_node(20.0, 20.0, Color::RED)],
        ..Default::default()
    };
    direct_store.describe(&small);
    buffered_store.describe(&small);
    assert_parity_step(
        (&mut direct_store, &mut buffered_store),
        (&mut target_direct, &mut target_buffered),
        s1024,
        &mut pool,
        (&mut motion_d, &mut motion_b),
    );
}

fn test_retained_chunk(
    store: &SceneStore,
    rec: RecordRef,
    op_start: usize,
) -> (RetainedChunkKey, crate::retained_pass::RetainedSpan) {
    let mut builder = crate::retained_pass::RetainedKeyBuilder::new(
        store.id(),
        1.0,
        Point::default(),
        None,
        None,
        Point::default(),
        0,
    );
    builder.push_member(
        store.layer(rec.id).changes(),
        Point::default(),
        Point::default(),
        0,
    );
    let key = builder.finish().expect("chunk key");
    let span = crate::retained_pass::RetainedSpan {
        key,
        op_start,
        op_end: op_start + 1,
        first_record: rec,
    };
    (key, span)
}

#[test]
fn direct_walk_invalidates_only_overwritten_shown_chunks() {
    let store = two_box_store();
    let children: Vec<_> = store.root_layer().expect("root").children().collect();
    let rec_a = store.record_ref(children[0].id());
    let rec_b = store.record_ref(children[1].id());
    let (key_a, span_a) = test_retained_chunk(&store, rec_a, 0);
    let (key_b, span_b) = test_retained_chunk(&store, rec_b, 1);
    let bounds = |x| Rect {
        x,
        y: 0.0,
        width: 20.0,
        height: 20.0,
    };
    let (bounds_a, bounds_b) = (bounds(0.0), bounds(80.0));

    let mut target = TargetState::default();
    let mut pool = DamageRectsPool::producer();
    let mut damage = Damage::Full;
    target.begin(&store, TEST_SETTING, &mut pool);
    {
        let (_, mut writer) = target.direct_walk_parts(&store);
        writer.write_reach(
            rec_a,
            AreaKind::Drawn,
            Reach::Finite(bounds_a),
            ShownOwn::SameAsArea,
            Some(Point::default()),
        );
        writer.write_reach(
            rec_b,
            AreaKind::Drawn,
            Reach::Finite(bounds_b),
            ShownOwn::SameAsArea,
            Some(Point::new(80.0, 0.0)),
        );
    }
    let mut scenes = crate::scenes::FrameScenes::default();
    let mut out = scenes.open_root();
    out.push_retained_span(span_a);
    out.push_retained_span(span_b);
    let layer = out.close();
    target.end(
        &store,
        Some(scenes.view(layer)),
        ShownWrite::Direct,
        &mut damage,
        &mut pool,
    );

    let shrunk = TargetSetting {
        viewport: (90, 200),
        ..TEST_SETTING
    };
    target.begin(&store, shrunk, &mut pool);
    {
        let (validity, mut writer) = target.direct_walk_parts(&store);
        assert!(validity.valid_for_chunk(rec_a, key_a, bounds_a, shrunk));
        assert!(!validity.valid_for_chunk(rec_b, key_b, bounds_b, shrunk));
        writer.write_reach(
            rec_b,
            AreaKind::Drawn,
            Reach::Finite(bounds_b),
            ShownOwn::SameAsArea,
            Some(Point::new(80.0, 0.0)),
        );
    }
    let mut scenes2 = crate::scenes::FrameScenes::default();
    let retained_root = scenes2.open_root().close();
    target.end(
        &store,
        Some(scenes2.view(retained_root)),
        ShownWrite::Direct,
        &mut damage,
        &mut pool,
    );

    assert!(
        target
            .shown_validity()
            .valid_for_chunk(rec_a, key_a, bounds_a, shrunk)
    );
    assert!(
        !target
            .shown_validity()
            .valid_for_chunk(rec_b, key_b, bounds_b, shrunk)
    );
}
