use cranpose_core::{NodeId, RecordId};
use cranpose_render_common::scene_store::{
    RecordEvents, RecordKind, RecordSeed, SceneStamp, SceneStore, SceneVersion,
};

// Adds a layer for `node` under `parent` in the update in progress.
fn layer(store: &mut SceneStore, node: u32, parent: Option<RecordId>) -> RecordId {
    store.insert(RecordSeed {
        kind: RecordKind::Layer,
        node: Some(NodeId(node as usize)),
        parent,
    })
}

// A store that keeps the records each update stamps and holds a root layer
// with `children` layers, made in one update, with the root and the
// children.
fn store_with_children(children: u32) -> (SceneStore, RecordId, Vec<RecordId>) {
    let mut store = SceneStore::new();
    store.follow(RecordEvents::STAMPS);
    store.begin_update();
    let root = layer(&mut store, 1, None);
    let children = (0..children)
        .map(|child| layer(&mut store, 2 + child, Some(root)))
        .collect();
    store.finish_update();
    (store, root, children)
}

// The records `store` stamped since `read`, when it keeps them.
fn stamped_since(store: &SceneStore, read: SceneVersion) -> Option<Vec<RecordId>> {
    let stamps = store.stamps_since(Some(read))?;
    let record = |stamp: &SceneStamp| match stamp {
        SceneStamp::Record(record) => record.id,
        SceneStamp::Leaf { .. } => panic!("no record here owns a leaf"),
    };
    Some(stamps.iter().map(record).collect())
}

#[test]
fn an_update_stamps_each_record_it_made_or_changed_once() {
    let (mut store, root, children) = store_with_children(3);
    let before = store.version();

    store.begin_update();
    store.note_content_change(children[1]);
    store.note_property_change(children[1]);
    let made = layer(&mut store, 9, Some(root));
    store.note_content_change(made);
    store.finish_update();

    assert_eq!(stamped_since(&store, before), Some(vec![children[1], made]));
}

#[test]
fn a_reader_behind_by_two_updates_reads_the_stamps_of_both() {
    let (mut store, _, children) = store_with_children(3);
    let before = store.version();

    for &child in &children[..2] {
        store.begin_update();
        store.note_content_change(child);
        store.finish_update();
    }

    assert_eq!(stamped_since(&store, before), Some(children[..2].to_vec()));
}

#[test]
fn an_update_that_changes_nothing_stamps_no_record() {
    let (mut store, _, children) = store_with_children(2);
    store.begin_update();
    store.note_content_change(children[0]);
    store.finish_update();
    let before = store.version();

    store.begin_update();
    store.finish_update();

    assert_eq!(stamped_since(&store, before), Some(Vec::new()));
}

#[test]
fn an_update_that_stamps_more_records_than_the_journal_keeps_stamps_none() {
    let (mut store, _, children) = store_with_children(400);
    let before = store.version();

    store.begin_update();
    for &child in &children {
        store.note_content_change(child);
    }
    store.finish_update();
    assert_eq!(stamped_since(&store, before), None);

    let after = store.version();
    store.begin_update();
    store.note_content_change(children[7]);
    store.finish_update();
    assert_eq!(
        stamped_since(&store, after),
        Some(vec![children[7]]),
        "the next update keeps its stamps again"
    );
}

#[test]
fn a_store_changed_in_every_update_keeps_its_heap_once_warm() {
    let (mut store, _, children) = store_with_children(6);
    let heap: Vec<usize> = (0..200)
        .map(|_| {
            store.begin_update();
            for &child in &children {
                store.note_content_change(child);
            }
            store.finish_update();
            store.heap_bytes()
        })
        .collect();
    assert!(
        heap[64..].iter().all(|&bytes| bytes == heap[64]),
        "the store's heap after each update: {heap:?}"
    );
}

#[test]
fn a_cleared_store_loses_its_stamps() {
    let (mut store, _, children) = store_with_children(2);
    let before = store.version();
    store.begin_update();
    store.note_content_change(children[0]);
    store.clear();
    assert_eq!(stamped_since(&store, before), None);
}

#[test]
fn animating_render_effect_uniforms_keeps_target_content_hash_and_avoids_churn() {
    use cranpose_ui_graphics::{GraphicsLayer, RenderEffect, RuntimeShader};

    let (mut store, _, children) = store_with_children(2);
    let target = children[0];

    let mut shader = RuntimeShader::new("// animated uniform scene store test");
    shader.set_float(0, 0.1);
    let layer_a = GraphicsLayer {
        render_effect: Some(RenderEffect::runtime_shader(shader.clone())),
        ..GraphicsLayer::default()
    };

    store.begin_update();
    store.set_graphics_layer(target, Some(&layer_a));
    store.finish_update();

    let initial_content_hash = store.layer(target).target_content_hash();
    let initial_effect_hash = store.layer(target).effect_hash();

    for step in 1u8..=4 {
        let mut next_shader = shader.clone();
        next_shader.set_float(0, f32::from(step) * 0.2);
        let next_layer = GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(next_shader)),
            ..GraphicsLayer::default()
        };
        store.begin_update();
        store.set_graphics_layer(target, Some(&next_layer));
        store.finish_update();

        let view = store.layer(target);
        assert_eq!(
            view.target_content_hash(),
            initial_content_hash,
            "animating shader uniforms on step {step} must preserve target_content_hash"
        );
        assert_ne!(
            view.effect_hash(),
            initial_effect_hash,
            "animating shader uniforms on step {step} must update effect_hash"
        );
        #[cfg(feature = "window-damage")]
        assert!(
            !view.content_churns(store.update()),
            "animating shader uniforms on step {step} must not trip content_churns"
        );
    }
}

fn carried_hash_shader(value: f32) -> cranpose_ui_graphics::RenderEffect {
    let mut shader = cranpose_ui_graphics::RuntimeShader::new("// carried hash invalidation test");
    shader.set_float(0, value);
    cranpose_ui_graphics::RenderEffect::runtime_shader(shader)
}

fn carried_hash_store() -> (SceneStore, RecordId, RecordId, RecordId) {
    use cranpose_render_common::{
        graph::{DrawRunNode, LayerNode, PrimitivePhase, RenderNode},
        scene_store::ItemRef,
    };
    use cranpose_ui_graphics::{Brush, Color, DrawPrimitive, GraphicsLayer, Rect, Size};

    let make_child = |node_id: usize| LayerNode {
        node_id: Some(NodeId(node_id)),
        size: Size::new(40.0, 40.0),
        children: vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            vec![DrawPrimitive::Rect {
                rect: Rect::from_size(Size::new(20.0, 20.0)),
                brush: Brush::solid(Color(0.2, 0.2, 0.2, 1.0)),
                stroke: None,
            }],
        ))],
        ..Default::default()
    };
    let root_node = LayerNode {
        node_id: Some(NodeId(1)),
        size: Size::new(200.0, 100.0),
        graphics_layer: GraphicsLayer {
            render_effect: Some(carried_hash_shader(0.1)),
            ..GraphicsLayer::default()
        }
        .into(),
        children: vec![
            RenderNode::Layer(Box::new(make_child(2))),
            RenderNode::Layer(Box::new(make_child(3))),
        ],
        ..Default::default()
    };
    let mut store = SceneStore::new();
    store.describe(&root_node);
    let root = store.root().expect("described store has root");
    let children: Vec<RecordId> = store
        .layer(root)
        .items()
        .filter_map(|item| match item {
            ItemRef::Layer(child) => Some(child.id()),
            _ => None,
        })
        .collect();
    (store, root, children[0], children[1])
}

#[test]
fn carried_composite_hash_invalidates_when_descendant_changes_in_same_update() {
    use cranpose_render_common::{
        graph::{DrawPrimitiveNode, ProjectiveTransform},
        scene_store::{Leaf, RecordFlags},
    };
    use cranpose_ui_graphics::{Brush, Color, DrawPrimitive, GraphicsLayer, Point, Rect, Size};

    let (mut store, root, child_leaf, child_layer) = carried_hash_store();
    let hash0 = store.layer(root).target_content_hash();
    let set_root_uniform = |store: &mut SceneStore, value: f32| {
        let next = GraphicsLayer {
            render_effect: Some(carried_hash_shader(value)),
            ..GraphicsLayer::default()
        };
        store.set_graphics_layer(root, Some(&next));
    };

    // Same update: root carries hash on uniform change, then child redraws.
    store.begin_update();
    set_root_uniform(&mut store, 0.2);
    let draw = store.add_draw(DrawPrimitiveNode {
        clip: None,
        primitive: DrawPrimitive::Rect {
            rect: Rect::from_size(Size::new(20.0, 20.0)),
            brush: Brush::solid(Color(0.2, 0.8, 0.6, 1.0)),
            stroke: None,
        },
    });
    store.write_leaf(
        child_leaf,
        Leaf {
            node: NodeId(2),
            origin_in_parent: Point::ZERO,
            content_offset: Point::ZERO,
            size: Size::new(40.0, 40.0),
            flags: RecordFlags::default(),
        },
        &[draw],
    );
    store.finish_update();
    let hash1 = store.layer(root).target_content_hash();
    assert_ne!(
        hash1, hash0,
        "child content change in same update must invalidate carried target_content_hash"
    );

    // Same update: root carries hash on uniform change, then child moves.
    store.begin_update();
    set_root_uniform(&mut store, 0.3);
    store.set_placement(
        child_layer,
        Point::new(12.0, 4.0),
        Some(ProjectiveTransform::translation(12.0, 4.0)),
    );
    store.finish_update();
    let hash2 = store.layer(root).target_content_hash();
    assert_ne!(
        hash2, hash1,
        "child move in same update must invalidate carried target_content_hash"
    );

    // Same update: root carries hash on uniform change, then child alpha changes.
    store.begin_update();
    set_root_uniform(&mut store, 0.4);
    let faded = GraphicsLayer {
        alpha: 0.5,
        ..GraphicsLayer::default()
    };
    store.set_graphics_layer(child_layer, Some(&faded));
    store.finish_update();
    let hash3 = store.layer(root).target_content_hash();
    assert_ne!(
        hash3, hash2,
        "child property change in same update must invalidate carried target_content_hash"
    );
}

// A root with a runtime shader over a layer whose own layer draws a rect: the
// store, the root, the middle layer and the bottom layer.
fn carried_hash_chain() -> (SceneStore, RecordId, RecordId, RecordId) {
    use cranpose_render_common::{
        graph::{DrawRunNode, LayerNode, PrimitivePhase, RenderNode},
        scene_store::ItemRef,
    };
    use cranpose_ui_graphics::{Brush, Color, DrawPrimitive, GraphicsLayer, Rect, Size};

    let bottom = LayerNode {
        node_id: Some(NodeId(3)),
        size: Size::new(40.0, 40.0),
        children: vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            vec![DrawPrimitive::Rect {
                rect: Rect::from_size(Size::new(20.0, 20.0)),
                brush: Brush::solid(Color(0.2, 0.2, 0.2, 1.0)),
                stroke: None,
            }],
        ))],
        ..Default::default()
    };
    let middle = LayerNode {
        node_id: Some(NodeId(2)),
        size: Size::new(100.0, 100.0),
        children: vec![RenderNode::Layer(Box::new(bottom))],
        ..Default::default()
    };
    let root_node = LayerNode {
        node_id: Some(NodeId(1)),
        size: Size::new(200.0, 100.0),
        graphics_layer: GraphicsLayer {
            render_effect: Some(carried_hash_shader(0.1)),
            ..GraphicsLayer::default()
        }
        .into(),
        children: vec![RenderNode::Layer(Box::new(middle))],
        ..Default::default()
    };
    let mut store = SceneStore::new();
    store.describe(&root_node);
    let root = store.root().expect("described store has root");
    let first_layer = |store: &SceneStore, parent: RecordId| {
        store
            .layer(parent)
            .items()
            .find_map(|item| match item {
                ItemRef::Layer(child) => Some(child.id()),
                _ => None,
            })
            .expect("a layer under the parent")
    };
    let middle = first_layer(&store, root);
    let bottom = first_layer(&store, middle);
    (store, root, middle, bottom)
}

#[test]
fn carried_composite_hash_invalidates_when_a_deeper_descendant_changes_in_same_update() {
    use cranpose_render_common::scene_store::{Leaf, RecordFlags};
    use cranpose_ui_graphics::{Brush, Color, DrawPrimitive, GraphicsLayer, Point, Rect, Size};

    let (mut store, root, middle, bottom) = carried_hash_chain();
    let redraw_bottom = |store: &mut SceneStore, green: f32| {
        let draw = store.add_draw(cranpose_render_common::graph::DrawPrimitiveNode {
            clip: None,
            primitive: DrawPrimitive::Rect {
                rect: Rect::from_size(Size::new(20.0, 20.0)),
                brush: Brush::solid(Color(0.2, green, 0.6, 1.0)),
                stroke: None,
            },
        });
        store.write_leaf(
            bottom,
            Leaf {
                node: NodeId(3),
                origin_in_parent: Point::ZERO,
                content_offset: Point::ZERO,
                size: Size::new(40.0, 40.0),
                flags: RecordFlags::default(),
            },
            &[draw],
        );
    };
    let root0 = store.layer(root).target_content_hash();

    // The root carries its hash on a uniform change, then a record two
    // levels below it redraws.
    store.begin_update();
    store.set_graphics_layer(
        root,
        Some(&GraphicsLayer {
            render_effect: Some(carried_hash_shader(0.2)),
            ..GraphicsLayer::default()
        }),
    );
    redraw_bottom(&mut store, 0.8);
    store.finish_update();
    let root1 = store.layer(root).target_content_hash();
    assert_ne!(
        root1, root0,
        "a change two levels below a carried root must invalidate its target_content_hash"
    );

    // The middle layer carries its hash on an alpha change, then the layer
    // below it redraws.
    let middle0 = store.layer(middle).target_content_hash();
    store.begin_update();
    store.set_graphics_layer(
        middle,
        Some(&GraphicsLayer {
            alpha: 0.5,
            ..GraphicsLayer::default()
        }),
    );
    redraw_bottom(&mut store, 0.4);
    store.finish_update();
    assert_ne!(
        store.layer(middle).target_content_hash(),
        middle0,
        "a change below a carried layer must invalidate its target_content_hash"
    );
}
