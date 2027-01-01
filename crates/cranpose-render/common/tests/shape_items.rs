use std::sync::Arc;

use cranpose_render_common::scene_store::{Item, RecordedShapes, SceneStore};
use cranpose_ui_graphics::{
    ArcRecordArgs, BlendMode, Brush, BrushRecord, Color, DrawPrimitive, GradientStopRecord, Point,
    RecordLane, RecordSegment, Rect, ShapeRecordBody, ShapeRecordCurve, ShapeRecorder, Stroke,
};

// Shape items that fill one chunk but its last shape. Every sixteenth
// stays, a gradient rect beside a stroked arc; the others are solid rects.
const ITEMS: u32 = 240;
// The shapes a chunk takes, and the empty chunks the store keeps for reuse.
const CHUNK_SHAPES: u32 = 256;
const KEPT_EMPTY_CHUNKS: u32 = 4;
const STAYS_EVERY: u32 = 16;

fn solid(index: u32, recorder: &mut ShapeRecorder) {
    let at = index as f32;
    let rect = Rect {
        x: at,
        y: at,
        width: 10.0,
        height: 8.0,
    };
    recorder.push_rect(
        rect,
        Brush::solid(Color(at / 4096.0, 0.5, 0.0, 1.0)).in_scope(rect),
        None,
        BlendMode::SrcOver,
    );
}

fn record(index: u32, recorder: &mut ShapeRecorder) {
    let at = index as f32;
    let rect = Rect {
        x: at,
        y: at,
        width: 10.0,
        height: 8.0,
    };
    if !index.is_multiple_of(STAYS_EVERY) {
        solid(index, recorder);
        return;
    }
    let gradient = Brush::linear_gradient_range(
        vec![Color(1.0, 0.0, at / 256.0, 1.0), Color(0.0, 0.0, 1.0, 0.5)],
        Point { x: at, y: 0.0 },
        Point {
            x: at + 10.0,
            y: 8.0,
        },
    );
    recorder.push_rect(rect, gradient.in_scope(rect), None, BlendMode::SrcOver);
    recorder.push_arc(
        rect,
        &ArcRecordArgs {
            brush: gradient.in_scope(rect),
            center: Point {
                x: at + 5.0,
                y: 4.0,
            },
            radius: 4.0,
            start_angle: 0.25,
            sweep_angle: 2.0 + at / 256.0,
            stroke: Some(Stroke::new(1.5)),
            inner_radius: 0.0,
            blend_mode: BlendMode::SrcOver,
        },
    );
}

// What an item draws: the primitives it was recorded from, and what the GPU
// reads apart from where in its chunk the item lies.
#[derive(Debug, PartialEq)]
enum Drawn {
    Primitive(DrawPrimitive),
    Segment(RecordSegment),
    Shape(ShapeRecordBody, ShapeRecordCurve),
    Brush(BrushRecord, Vec<GradientStopRecord>, Option<Vec<f32>>),
}

fn shapes_of(store: &SceneStore, item: Item) -> RecordedShapes<'_> {
    let shapes = store.shapes(item).recorded();
    shapes.expect("every item of the tests draws a shape")
}

fn drawn(store: &SceneStore, item: Item) -> Vec<Drawn> {
    let shape = store.shapes(item);
    let RecordedShapes {
        recorder, segments, ..
    } = shapes_of(store, item);
    let tables = recorder.tables();
    let mut drawn: Vec<Drawn> = shape.primitives().map(Drawn::Primitive).collect();
    for segment in &tables.segments[segments.start as usize..segments.end as usize] {
        drawn.push(Drawn::Segment(RecordSegment {
            start: 0,
            ..*segment
        }));
        if segment.lane != RecordLane::Shapes {
            continue;
        }
        for index in segment.range() {
            let body = tables.shapes.bodies()[index];
            drawn.push(Drawn::Shape(
                ShapeRecordBody { brush: 0, ..body },
                tables.shapes.curves()[index],
            ));
            if let Some(brush) = body.brush.checked_sub(1) {
                let brush = tables.brushes()[brush as usize];
                let stops =
                    brush.stop_start as usize..(brush.stop_start + brush.stop_count) as usize;
                let explicit = brush.explicit_start as usize
                    ..brush.explicit_start.saturating_add(brush.explicit_len) as usize;
                drawn.push(Drawn::Brush(
                    BrushRecord {
                        stop_start: 0,
                        explicit_start: 0,
                        ..brush
                    },
                    tables.stops()[stops].to_vec(),
                    tables.explicit_stops().get(explicit).map(<[f32]>::to_vec),
                ));
            }
        }
    }
    drawn
}

// The items that stay of a chunk the others of their frame left, each with
// what it draws, and the chunk as a frame packet in flight holds it, with
// its fingerprint and shape count then.
type Staying = (Vec<(Item, Vec<Drawn>)>, Arc<ShapeRecorder>, (u64, usize));

fn staying_items(store: &mut SceneStore) -> Staying {
    let (mut staying, mut going) = (Vec::new(), Vec::new());
    for index in 0..ITEMS {
        let item = store.add_shapes(u64::from(index), |recorder| record(index, recorder));
        if index.is_multiple_of(STAYS_EVERY) {
            staying.push((item, drawn(store, item)));
        } else {
            going.push(item);
        }
    }
    let lease = Arc::clone(shapes_of(store, staying[0].0).recorder);
    let leased = (lease.fingerprint(), lease.tables().shapes.len());
    for item in going {
        store.remove_item(item);
    }
    (staying, lease, leased)
}

// The updates a store begins after a chunk goes sparse before its staying
// items move out of it.
const UPDATES_BEFORE_A_MOVE: u32 = 3;

#[test]
fn staying_shapes_draw_as_recorded_after_they_move_out_of_a_held_chunk() {
    let mut store = SceneStore::new();
    // The packet holds the chunk, so the next item records into another.
    let (staying, lease, leased) = staying_items(&mut store);
    store.add_shapes(u64::from(ITEMS), |recorder| solid(ITEMS, recorder));
    for _ in 0..UPDATES_BEFORE_A_MOVE {
        store.begin_update();
        store.finish_update();
    }
    for (item, recorded) in &staying {
        assert!(
            !Arc::ptr_eq(shapes_of(&store, *item).recorder, &lease),
            "a staying item leaves the chunk the others of its frame left"
        );
        assert_eq!(
            &drawn(&store, *item),
            recorded,
            "a staying item draws what it recorded after it moves"
        );
    }
    assert_eq!(
        (lease.fingerprint(), lease.tables().shapes.len()),
        leased,
        "the packet reads the chunk as it held it"
    );
}

#[test]
fn staying_shapes_draw_as_recorded_while_packets_hold_their_chunks() {
    let mut store = SceneStore::new();
    let (staying, lease, leased) = staying_items(&mut store);
    // Chunks of items that all go but one, which packets in flight hold:
    // none takes shapes again while a packet holds it.
    let mut packets = Vec::new();
    for group in 0..=KEPT_EMPTY_CHUNKS {
        let first = ITEMS + group * CHUNK_SHAPES;
        let items: Vec<_> = (first..first + CHUNK_SHAPES)
            .map(|index| store.add_shapes(u64::from(index), |recorder| solid(index, recorder)))
            .collect();
        let packet = Arc::clone(shapes_of(&store, items[0]).recorder);
        packets.push((packet.fingerprint(), packet));
        for &item in &items[1..] {
            store.remove_item(item);
        }
    }
    let index = ITEMS + (KEPT_EMPTY_CHUNKS + 1) * CHUNK_SHAPES;
    store.add_shapes(u64::from(index), |recorder| solid(index, recorder));
    for (item, recorded) in &staying {
        assert_eq!(
            &drawn(&store, *item),
            recorded,
            "a staying item draws what it recorded"
        );
    }
    assert_eq!(
        (lease.fingerprint(), lease.tables().shapes.len()),
        leased,
        "the packet reads the chunk as it held it"
    );
    for (print, packet) in &packets {
        assert_eq!(
            packet.fingerprint(),
            *print,
            "a packet reads the chunk of the items that went as it held it"
        );
    }
}
