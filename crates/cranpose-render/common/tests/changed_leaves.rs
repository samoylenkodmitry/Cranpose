//! A column draws its simple boxes itself. An update that changes some of them
//! reports where each of these drew and draws, and nothing of the others; the
//! column's reach stays the boxes that it paints.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_render_common::{
    graph_scene::Scene,
    scene_store::{
        ItemRef, JournalRead, LayerEntry, LayerRef, Reach, RecordEvent, RecordEvents, SceneVersion,
    },
};
use cranpose_ui::{Box, BoxSpec, Color, Column, ColumnSpec, Modifier, Size, run_test_composition};
use cranpose_ui_graphics::{Brush, DrawPrimitive, Point, Rect};

use crate::scene_probe::{initial_graph, update_scene};

const VIEWPORT: Size = Size::new(240.0, 400.0);
const BOXES: usize = 12;
const RED: Color = Color(1.0, 0.0, 0.0, 1.0);
const BLUE: Color = Color(0.0, 0.0, 1.0, 1.0);

#[derive(Clone, Copy, PartialEq)]
struct Look {
    color: Color,
    aside: f32,
    height: f32,
}

const STILL: Look = Look {
    color: RED,
    aside: 0.0,
    height: 10.0,
};

#[derive(Clone, Copy)]
struct Page {
    boxes: [MutableState<Look>; BOXES],
    inset: MutableState<f32>,
}

fn boxes(page: Page) {
    Column(
        Modifier::empty().padding_each(page.inset.get(), 5.0, 0.0, 0.0),
        ColumnSpec::default(),
        move || {
            for (index, look) in page.boxes.into_iter().enumerate() {
                // A box that cuts its content keeps a record of its own among
                // the boxes that the column draws.
                let place = if index % 5 == 3 {
                    Modifier::empty().clip_to_bounds()
                } else {
                    Modifier::empty()
                };
                let look = look.get();
                Box(
                    place
                        .offset(look.aside, 0.0)
                        .size(Size::new(40.0, look.height))
                        .background(look.color),
                    BoxSpec::default(),
                    || {},
                );
            }
        },
    );
}

// Where each box of the scene paints, in the window, and its color, in draw
// order.
fn painted(layer: LayerRef<'_>, corner: Point, out: &mut Vec<(Rect, Color)>) {
    let offset = layer.content_offset();
    let mut paint = |item: ItemRef<'_>, at: Point| {
        if let ItemRef::Shape(shape) = item {
            out.extend(shape.primitives().filter_map(|primitive| match primitive {
                DrawPrimitive::Rect {
                    rect,
                    brush: Brush::Solid(color),
                    ..
                } => Some((rect.translate(at.x, at.y), color)),
                _ => None,
            }));
        }
    };
    let mut children = Vec::new();
    for entry in layer.entries() {
        match entry {
            LayerEntry::OwnedLeaf(leaf) => {
                let origin = leaf.origin();
                let at = Point::new(
                    corner.x + offset.x + origin.x,
                    corner.y + offset.y + origin.y,
                );
                for index in leaf.item_range() {
                    paint(layer.item(index).expect("the leaf's item"), at);
                }
            }
            LayerEntry::Item(ItemRef::Layer(child) | ItemRef::Leaf(child)) => children.push(child),
            LayerEntry::Item(item) => paint(item, corner),
        }
    }
    for child in children {
        let origin = child.origin();
        painted(
            child,
            Point::new(corner.x + origin.x, corner.y + origin.y),
            out,
        );
    }
}

fn boxes_of(scene: &Scene) -> Vec<(Rect, Color)> {
    let mut out = Vec::new();
    painted(
        scene.root_layer().expect("a scene"),
        Point::default(),
        &mut out,
    );
    out.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
    assert_eq!(out.len(), BOXES, "the scene paints every box");
    out
}

// Where the own draws of the scene's records changed since `read`, in the
// window: each record lies at the window's corner.
fn redrawn(scene: &Scene, read: SceneVersion) -> Vec<Rect> {
    let JournalRead::Changes(entries) = scene.store().changes_since(Some(read)) else {
        panic!("the store keeps the changes of one update");
    };
    entries
        .iter()
        .filter_map(|entry| match entry.event {
            RecordEvent::Redrawn(Reach::Finite(rect)) => Some(rect),
            RecordEvent::Redrawn(reach) => panic!("a box redraws a known rect, not {reach:?}"),
            _ => None,
        })
        .collect()
}

fn holds(outer: Rect, inner: Rect) -> bool {
    outer.union(inner) == outer
}

#[test]
fn a_column_reports_the_boxes_that_changed_alone() {
    let slot = Rc::new(RefCell::new(None::<Page>));
    let capture = Rc::clone(&slot);
    let mut composition = run_test_composition(move || {
        let page = remember(|| Page {
            boxes: std::array::from_fn(|_| mutableStateOf(STILL)),
            inset: mutableStateOf(6.0),
        })
        .with(|page| *page);
        *capture.borrow_mut() = Some(page);
        boxes(page);
    });
    let root = composition.root().expect("a root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    scene.follow(RecordEvents::ALL);
    let page = slot.borrow().expect("the page");

    let blue = Look {
        color: BLUE,
        ..STILL
    };
    let aside = Look {
        aside: 90.0,
        ..STILL
    };
    let taller = Look {
        height: 17.0,
        ..STILL
    };
    // The boxes that an update changes, and the padding it sets.
    let updates: [(&[(usize, Look)], f32); 11] = [
        (&[], 9.0),
        (&[], 6.0),
        (&[(1, blue), (10, blue)], 6.0),
        (&[(1, STILL), (5, blue)], 6.0),
        (&[(10, aside)], 6.0),
        (&[(10, blue), (0, blue)], 6.0),
        (&[(4, taller)], 6.0),
        (&[(4, STILL), (9, blue)], 6.0),
        (&[(7, blue)], 11.0),
        (&[(7, STILL)], 11.0),
        (&[(11, aside), (2, aside)], 11.0),
    ];
    for (update, (looks, inset)) in updates.into_iter().enumerate() {
        let before = boxes_of(&scene);
        let read = scene.store().version();
        for &(at, look) in looks {
            page.boxes[at].set(look);
        }
        page.inset.set(inset);
        update_scene(&mut composition, root, VIEWPORT, &mut scene);
        scene.refresh_reach();

        let after = boxes_of(&scene);
        let reach = scene.root_layer().map(LayerRef::reach);
        let painted = after
            .iter()
            .map(|(rect, _)| *rect)
            .reduce(|a, b| a.union(b));
        assert_eq!(
            reach,
            painted.map(Reach::Finite),
            "update {update}: the scene reaches the boxes it paints"
        );

        let parts = redrawn(&scene, read);
        let changed = |at: &usize| before[*at] != after[*at] && at % 5 != 3;
        for at in (0..BOXES).filter(changed) {
            for (rect, _) in [before[at], after[at]] {
                assert!(
                    parts.iter().any(|part| holds(*part, rect)),
                    "update {update}: box {at} at {rect:?} is redrawn, not {parts:?} alone"
                );
            }
        }
        for part in &parts {
            assert!(
                (0..BOXES).filter(changed).any(|at| {
                    let (old, new) = (before[at].0, after[at].0);
                    [old, new, old.union(new)].contains(part)
                }),
                "update {update}: no changed box lies at {part:?}"
            );
        }
    }
}
