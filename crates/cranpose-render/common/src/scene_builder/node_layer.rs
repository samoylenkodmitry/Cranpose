// How a layout node lowers into the layer that draws it: its layer
// properties, its own draws and text around its child layers, and the
// wrapper of the draws chained before its graphics layer.

use std::rc::Rc;

use cranpose_core::{MemoryApplier, NodeId, RecordId};
use cranpose_ui::{ModifierNodeSlices, OuterLayerSlice, Point, Rect, Size, widgets::LayoutState};
use cranpose_ui_graphics::{CompositingStrategy, DrawPlacement, GraphicsLayer, LayerShape};
use smallvec::SmallVec;

use super::{
    DrawPass, DrawTarget, Inherited, Level, NodeCommands, NodeDraws, OwnDraws, SlicesView,
    SnapshotNodeData, TranslateAncestorContext, append_draw_nodes,
    direct_layer::{RecordFreshness, write_node_layer_by_id},
    draw_nodes,
    draw_recording::background_shape_item,
    layer_node_capacity, note_space_change,
    owned_leaf::{ChildSink, LeafOwnership, lower_child_into},
    read_placed_node_data, shaped_graphics_layer, shaped_outer_graphics_layer, text_item,
};
use crate::{
    graph::{CachePolicy, HitTestNode, IsolationReasons, PrimitivePhase, ProjectiveTransform},
    layer_transform::{
        laid_out_transform_to_window, layer_scales_or_rotates, layer_transform_to_parent,
    },
    scene_store::{
        HeadKind, Item, LayerHead, LayerRef, OwnedLeaf, RecordFlags, RecordKind, RecordSeed,
        SceneStore,
    },
};

#[derive(Clone, Copy)]
pub(super) struct LowerContext {
    pub(super) inherited: Inherited,
    pub(super) parent_abs: Option<AbsOrigin>,
}

impl LowerContext {
    pub(super) fn root() -> Self {
        Self {
            inherited: Inherited {
                motion_context_animated: false,
                parent_content_offset: Point { x: 0.0, y: 0.0 },
            },
            parent_abs: cranpose_ui::window_geometry_sinks_in_use().then_some(AbsOrigin::ROOT),
        }
    }

    // What a child lowers with beneath `ancestors`.
    pub(super) fn beneath(ancestors: TranslateAncestorContext<'_>, store: &SceneStore) -> Self {
        Self {
            inherited: ancestors.inherited,
            parent_abs: ancestors.parent_abs.resolve(store).copied(),
        }
    }
}

struct NodeFrame {
    local_bounds: Rect,
    node_bounds: Option<Rect>,
    placement: Point,
    content_offset: Point,
    translated_content_offset: Point,
}

fn node_layer_head<'a>(
    node_id: NodeId,
    slices: &'a SlicesView<'_>,
    general: &'a ModifierNodeSlices,
    frame: NodeFrame,
    graphics_layer: Option<&'a GraphicsLayer>,
    context: LowerContext,
) -> LayerHead<'a> {
    let clip_to_bounds = general.clip_to_bounds();
    let own_motion_context_animated = general.motion_context_animated();
    let translated_content_context = general.translated_content_context();
    let (transform_to_parent, isolation, cache_policy) = match graphics_layer {
        None => (None, IsolationReasons::default(), CachePolicy::None),
        Some(properties) => {
            let isolation = isolation_reasons(properties);
            (
                placed_transform(
                    frame.local_bounds,
                    frame.placement,
                    properties,
                    context.inherited.parent_content_offset,
                ),
                isolation,
                layer_cache_policy(properties, isolation),
            )
        }
    };
    LayerHead {
        kind: HeadKind::Node(node_id),
        local_bounds: frame.local_bounds,
        node_bounds: frame.node_bounds,
        transform_to_parent,
        content_offset: frame.content_offset,
        motion_context_animated: context.inherited.motion_context_animated
            || own_motion_context_animated,
        own_motion_context_animated,
        translated_content_context,
        translated_content_offset: if translated_content_context {
            frame.translated_content_offset
        } else {
            Point::default()
        },
        origin_in_parent: frame.placement,
        cache_policy,
        isolation,
        graphics_layer,
        clip_to_bounds,
        hit_test: slices
            .shared()
            .filter(|slices| general_slices_hit_something(slices)),
        has_origin_sinks: modifier_slices_have_origin_sinks(slices),
    }
}

// Starts writing `record` for `kind`, before its items: the records
// written beneath it are placed against `content_offset`.
pub(super) fn begin_record(
    store: &mut SceneStore,
    record: RecordId,
    kind: HeadKind,
    content_offset: Point,
) {
    let (record_kind, node) = kind.record();
    store.set_kind(record, record_kind, Some(node));
    store.set_content_offset(record, content_offset);
}

pub(super) fn assign_layer(store: &mut SceneStore, record: RecordId, head: &LayerHead<'_>) {
    let space = head
        .graphics_layer
        .is_some_and(|layer| layer.space.is_some());
    store.write_head(record, head);
    if space {
        note_space_change();
    }
}

pub(super) fn assign_fresh_layer(store: &mut SceneStore, record: RecordId, head: &LayerHead<'_>) {
    let space = head
        .graphics_layer
        .is_some_and(|layer| layer.space.is_some());
    store.write_fresh_head(record, head);
    if space {
        note_space_change();
    }
}

// Writes the bounds of `record`, which the caller notes; `false` when they
// stay.
#[inline]
pub(super) fn set_bounds(
    store: &mut SceneStore,
    record: RecordId,
    local_bounds: Rect,
    node_bounds: Option<Rect>,
) -> bool {
    let size = node_bounds.unwrap_or(local_bounds);
    let resized = store.write_size(record, size.width, size.height);
    store.write_layer_bounds(record, node_bounds.map(|_| local_bounds)) | resized
}

// The transform that places a layer with `graphics_layer` at `placement`
// in content offset by `parent_content_offset`; `None` when a translation
// to the placement alone does.
pub(super) fn placing_transform(
    local_bounds: Rect,
    placement: Point,
    graphics_layer: Option<&GraphicsLayer>,
    parent_content_offset: Point,
) -> Option<ProjectiveTransform> {
    graphics_layer
        .and_then(|layer| placed_transform(local_bounds, placement, layer, parent_content_offset))
}

fn placed_transform(
    local_bounds: Rect,
    placement: Point,
    graphics_layer: &GraphicsLayer,
    parent_content_offset: Point,
) -> Option<ProjectiveTransform> {
    if !layer_scales_or_rotates(graphics_layer) {
        if graphics_layer.translation_x.to_bits() == 0
            && graphics_layer.translation_y.to_bits() == 0
        {
            return None;
        }
        return Some(ProjectiveTransform::translation(
            placement.x + graphics_layer.translation_x + parent_content_offset.x,
            placement.y + graphics_layer.translation_y + parent_content_offset.y,
        ));
    }
    let transform = layer_transform_to_parent(local_bounds, placement, graphics_layer);
    Some(if parent_content_offset == Point::default() {
        transform
    } else {
        transform.then(ProjectiveTransform::translation(
            parent_content_offset.x,
            parent_content_offset.y,
        ))
    })
}

// A node's own draws and text, as the items of its record are written: the
// draws behind its content and its text, then, after its children, the
// draws over it.
pub(super) struct NodeContent<'a> {
    pub(super) draws: NodeDraws<'a>,
    slices: &'a SlicesView<'a>,
}

impl<'a> NodeContent<'a> {
    // The content of the node `node_id`, whose slices are `slices`, in
    // `record`.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn of(
        record: RecordId,
        node_id: NodeId,
        slices: &'a SlicesView<'a>,
        draws: DrawTarget,
    ) -> Self {
        let outer_count = slices
            .general()
            .map_or(0, ModifierNodeSlices::outer_draw_command_count);
        Self {
            draws: NodeDraws {
                parent: record,
                commands: NodeCommands {
                    node_id,
                    commands: &slices.general_draw_commands()[outer_count..],
                    first_index: outer_count,
                },
                target: draws,
            },
            slices,
        }
    }

    // Writes the draws behind the content, then the text. Returns whether a
    // command draws over the content.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn write_behind(
        &self,
        store: &mut SceneStore,
        (list, own): (&mut Vec<Item>, &mut OwnDraws<'_>),
    ) -> bool {
        if let Some(background) = self.slices.single_background() {
            list.push(background_shape_item(
                store,
                own,
                background.shape_in(self.draws.target.size),
                background.color(),
            ));
            return false;
        }
        let over = append_draw_nodes(
            store,
            &self.draws,
            (list, own),
            DrawPass::Record(DrawPlacement::Behind),
            PrimitivePhase::BeforeChildren,
        );
        if self.slices.has_text() {
            let node_id = self.draws.commands.node_id;
            list.extend(text_item(
                store,
                own,
                node_id,
                self.slices,
                self.draws.target.size,
            ));
        }
        over
    }

    // Writes the draws over the content; the draws behind it start at
    // `first_draw` of `list`.
    #[inline]
    pub(super) fn write_over(
        &self,
        store: &mut SceneStore,
        (list, own): (&mut Vec<Item>, &mut OwnDraws<'_>),
        first_draw: usize,
    ) {
        append_draw_nodes(
            store,
            &self.draws,
            (list, own),
            DrawPass::OverlayFromOutput(first_draw),
            PrimitivePhase::AfterChildren,
        );
    }
}

pub(super) fn write_node_content(
    store: &mut SceneStore,
    record: RecordId,
    (list, own): (&mut Vec<Item>, &mut OwnDraws<'_>),
    slices: &SlicesView<'_>,
    draws: DrawTarget,
    (kept, written): (usize, usize),
    write_children: impl FnOnce(&mut SceneStore, &mut Vec<Item>),
) {
    let node_id = store
        .node(record)
        .expect("a node's content is written into a record of that node");
    let content = NodeContent::of(record, node_id, slices, draws);
    list.reserve(
        layer_node_capacity(content.draws.commands.commands, written, slices.has_text())
            + usize::from(slices.single_background().is_some()),
    );
    let first_kept = list.len() - kept;
    let first_draw = list.len();
    let over = content.write_behind(store, (list, own));
    // The kept children go after the draws and text just written.
    list[first_kept..].rotate_left(kept);
    let first_draw = first_draw - kept;
    write_children(store, list);
    if over {
        content.write_over(store, (list, own), first_draw);
    }
}

// Writes a node's layer into `target`, whose items are empty: in `target`
// itself, or, when the node chains draws or outer layers before its innermost
// layer, in a record under a chain of wrapper records rooted at `target`.
// `write_content` writes the items of the node's innermost layer.
fn write_layer_with_outer(
    store: &mut SceneStore,
    target: RecordId,
    head: &LayerHead<'_>,
    levels: &[WrapperLevel<'_>],
    place: WrapperPlacement,
    draws: DrawTarget,
    write_content: impl FnOnce(&mut SceneStore, RecordId, &mut Vec<Item>, &mut Vec<OwnedLeaf>),
) {
    if levels.is_empty() {
        begin_record(store, target, head.kind, head.content_offset);
        let mut list = store.lists.take();
        let mut owned = store.lists.take_leaves();
        write_content(store, target, &mut list, &mut owned);
        store.write_items(target, &list);
        store.write_owned_leaves(target, &owned);
        store.lists.give(list);
        store.lists.give_leaves(owned);
        assign_layer(store, target, head);
        return;
    }
    let HeadKind::Node(node_id) = head.kind else {
        unreachable!("only a node's layer chains outer wrappers");
    };
    let mut wrappers: SmallVec<[RecordId; 4]> = SmallVec::with_capacity(levels.len());
    wrappers.push(target);
    begin_record(store, target, HeadKind::Wrapper(node_id), Point::default());
    for _ in 1..levels.len() {
        let parent = *wrappers.last().expect("at least one wrapper");
        let next = store.insert(RecordSeed {
            kind: RecordKind::Wrapper,
            node: Some(node_id),
            parent: Some(parent),
        });
        begin_record(store, next, HeadKind::Wrapper(node_id), Point::default());
        wrappers.push(next);
    }
    let innermost_wrapper = *wrappers.last().expect("at least one wrapper");
    let layer = store.insert(RecordSeed {
        kind: RecordKind::Layer,
        node: Some(node_id),
        parent: Some(innermost_wrapper),
    });
    begin_record(store, layer, head.kind, head.content_offset);
    let mut list = store.lists.take();
    let mut owned = store.lists.take_leaves();
    write_content(store, layer, &mut list, &mut owned);
    store.write_items(layer, &list);
    store.write_owned_leaves(layer, &owned);
    store.lists.give(list);
    store.lists.give_leaves(owned);
    assign_layer(store, layer, head);
    write_wrapper_chain(store, &wrappers, layer, levels, place, draws);
}

#[derive(Clone, Copy)]
pub(super) struct AbsOrigin {
    pub(super) content_origin: Point,
    // `None` inside a mesh surface, whose scene publishes its window
    // geometry.
    pub(super) window_transform: Option<ProjectiveTransform>,
    pub(super) clip: Option<Rect>,
}

impl AbsOrigin {
    pub(super) const ROOT: Self = Self {
        content_origin: Point { x: 0.0, y: 0.0 },
        window_transform: Some(ProjectiveTransform::identity()),
        clip: None,
    };

    pub(super) fn children_of(&self, layer: LayerRef<'_>) -> Self {
        let origin = layer.origin_in_parent();
        let content_offset = layer.content_offset();
        let top_left = Point {
            x: self.content_origin.x + origin.x,
            y: self.content_origin.y + origin.y,
        };
        let window_transform = laid_out_transform_to_window(
            self.window_transform,
            top_left,
            layer.local_bounds(),
            layer.graphics_layer(),
        );
        Self {
            content_origin: Point {
                x: self.content_origin.x + origin.x + content_offset.x,
                y: self.content_origin.y + origin.y + content_offset.y,
            },
            window_transform,
            clip: children_window_clip(self.clip, layer.clip_rect(), top_left, window_transform),
        }
    }
}

// The window rect left visible to the children of a node at `top_left`:
// `parent` narrowed by the node's own `local_clip`, mapped by the node's
// `to_window`.
pub(super) fn children_window_clip(
    parent: Option<Rect>,
    local_clip: Option<Rect>,
    top_left: Point,
    to_window: Option<ProjectiveTransform>,
) -> Option<Rect> {
    let (Some(local_clip), Some(to_window)) = (local_clip, to_window) else {
        return parent;
    };
    let window = to_window.bounds_for_rect(local_clip.translate(top_left.x, top_left.y));
    crate::primitive_emit::resolve_clip(parent, Some(window))
}

pub(super) fn lower_root_into(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    node_id: NodeId,
) -> bool {
    let Some(window_root) =
        read_placed_node_data(applier, node_id, Level::Root, |data| data.window_root)
    else {
        return false;
    };
    // Each placed node takes a record. Under the main window's root lie
    // all the nodes of the applier but those of other windows: room for
    // all of them spares the record arrays every doubling. Another
    // window's root holds a part of the nodes, so its arrays grow as
    // they go.
    if !window_root {
        let nodes = applier.len();
        // Simple leaves share their parent record instead of allocating
        // rows of their own, while node lookup still holds every node.
        store.reserve_records(nodes.div_ceil(2), nodes);
    }
    let root = match store.root() {
        Some(root) => (root, RecordFreshness::Existing),
        None => (
            store.insert(RecordSeed {
                kind: RecordKind::Layer,
                node: Some(node_id),
                parent: None,
            }),
            RecordFreshness::Fresh,
        ),
    };
    write_node_layer_by_id(
        applier,
        store,
        node_id,
        Level::Root,
        LowerContext::root(),
        root,
    );
    true
}

pub(super) fn hit_test_from_slices(slices: &SlicesView<'_>) -> Option<HitTestNode> {
    slices
        .shared()
        .filter(|slices| general_slices_hit_something(slices))
        .map(|handlers| HitTestNode {
            handlers: Rc::clone(handlers),
        })
}

pub(super) fn layer_and_node_bounds(
    slices: &ModifierNodeSlices,
    size: Size,
) -> (Rect, Option<Rect>) {
    let node_bounds = Rect::from_size(size);
    let layer_bounds = slices.layer_bounds(size);
    (
        layer_bounds,
        (layer_bounds != node_bounds).then_some(node_bounds),
    )
}

#[inline]
fn general_slices_hit_something(slices: &ModifierNodeSlices) -> bool {
    !slices.pointer_inputs().is_empty() || slices.pointer_icon().is_some()
}

#[inline]
pub(super) fn slices_hit_something(slices: &SlicesView<'_>) -> bool {
    slices.general().is_some_and(general_slices_hit_something)
}

// Works out the head of the layer of the node `node_id`, laid out as
// `layout_state` with `slices` under `context`, publishes the node's window
// geometry and hands `write` the head and the context its children lower
// with. The node's graphics layer stays in a slot here, which the head
// lends: a head returned by value would move the layer with it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GeometryPublish {
    Publish,
    Skip,
}

pub(super) fn with_node_layer<R>(
    node_id: NodeId,
    slices: &SlicesView<'_>,
    layout_state: &LayoutState,
    context: LowerContext,
    write: impl FnOnce(&LayerHead<'_>, LowerContext) -> R,
) -> R {
    with_node_layer_mode(
        node_id,
        slices,
        layout_state,
        context,
        GeometryPublish::Publish,
        write,
    )
}

pub(super) fn with_node_layer_mode<R>(
    node_id: NodeId,
    slices: &SlicesView<'_>,
    layout_state: &LayoutState,
    context: LowerContext,
    publish: GeometryPublish,
    write: impl FnOnce(&LayerHead<'_>, LowerContext) -> R,
) -> R {
    let size = layout_state.size();
    let placement = layout_state.position();
    let content_offset = layout_state.content_offset();
    let general = slices.general();
    let (local_bounds, node_bounds) = match general {
        None => (Rect::from_size(size), None),
        Some(general) => layer_and_node_bounds(general, size),
    };
    let shaped = general.and_then(|general| shaped_graphics_layer(general, local_bounds));
    let graphics_layer = shaped.as_deref();
    let mut child_abs = None;
    if context.parent_abs.is_some() {
        super::publish_node_geometry(
            layout_state,
            general,
            graphics_layer.unwrap_or(&GraphicsLayer::DEFAULT),
            local_bounds,
            context.parent_abs.as_ref(),
            publish,
            Some(&mut child_abs),
        );
    } else if let Some(general) = general
        && publish == GeometryPublish::Publish
    {
        general.publish_pointer_input_size(size);
    }
    let head = match general {
        None => LayerHead {
            kind: HeadKind::Node(node_id),
            local_bounds,
            node_bounds: None,
            transform_to_parent: None,
            content_offset,
            motion_context_animated: context.inherited.motion_context_animated,
            own_motion_context_animated: false,
            translated_content_context: false,
            translated_content_offset: Point::default(),
            origin_in_parent: placement,
            cache_policy: CachePolicy::None,
            isolation: IsolationReasons::default(),
            graphics_layer: None,
            clip_to_bounds: false,
            hit_test: None,
            has_origin_sinks: false,
        },
        Some(general) => node_layer_head(
            node_id,
            slices,
            general,
            NodeFrame {
                local_bounds,
                node_bounds,
                placement,
                content_offset,
                translated_content_offset: general
                    .translated_content_offset()
                    .unwrap_or(content_offset),
            },
            graphics_layer,
            context,
        ),
    };
    let child_context = LowerContext {
        inherited: Inherited {
            motion_context_animated: head.motion_context_animated,
            parent_content_offset: content_offset,
        },
        parent_abs: child_abs,
    };
    write(&head, child_context)
}

pub(super) fn write_node_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
    context: LowerContext,
    target: RecordId,
) {
    let SnapshotNodeData {
        layout_state,
        modifier_slices: slices,
        children,
        window_root: _,
    } = *data;
    let size = layout_state.size();
    if slices
        .general()
        .is_some_and(ModifierNodeSlices::follows_window)
    {
        store.window_followers.note(node_id);
    }
    with_node_layer(
        node_id,
        &slices,
        &layout_state,
        context,
        |head, child_context| {
            let draws = DrawTarget {
                size,
                motion_context_animated: head.motion_context_animated,
            };
            let levels = wrapper_levels(node_id, &slices);
            let place = WrapperPlacement {
                placement: head.origin_in_parent,
                parent_content_offset: context.inherited.parent_content_offset,
            };
            let ownership = LeafOwnership::from_head(head);
            write_layer_with_outer(
                store,
                target,
                head,
                &levels,
                place,
                draws,
                |store, record, list, owned| {
                    let written = (
                        0,
                        if ownership == LeafOwnership::Allowed {
                            children.len() * 2
                        } else {
                            children.len()
                        },
                    );
                    write_node_content(
                        store,
                        record,
                        (list, &mut OwnDraws::none()),
                        &slices,
                        draws,
                        written,
                        |store, list| {
                            let mut index = 0usize;
                            children.for_each(|child_id| {
                                lower_child_into(
                                    applier,
                                    store,
                                    (record, ownership),
                                    child_id,
                                    child_context,
                                    Some(ChildSink {
                                        list,
                                        owned,
                                        remaining: children.len() - index,
                                        #[cfg(feature = "window-damage")]
                                        content_offset: Point::default(),
                                        #[cfg(feature = "window-damage")]
                                        own_reach: None,
                                    }),
                                );
                                index += 1;
                            });
                        },
                    );
                },
            );
        },
    );
}

pub(super) struct OuterDraws {
    behind: Vec<Item>,
    overlay: Vec<Item>,
}

pub(super) struct WrapperLevel<'a> {
    pub(super) commands: Option<NodeCommands<'a>>,
    pub(super) outer: Option<OuterLayerSlice<'a>>,
}

#[derive(Clone, Copy)]
pub(super) struct WrapperPlacement {
    pub(super) placement: Point,
    pub(super) parent_content_offset: Point,
}

impl WrapperPlacement {
    pub(super) const INNER: Self = Self {
        placement: Point { x: 0.0, y: 0.0 },
        parent_content_offset: Point { x: 0.0, y: 0.0 },
    };
}

pub(super) fn wrapper_levels<'a>(
    node_id: NodeId,
    slices: &SlicesView<'a>,
) -> SmallVec<[WrapperLevel<'a>; 2]> {
    let Some(slices) = slices.general() else {
        return SmallVec::new();
    };
    let mut levels = SmallVec::new();
    let outer_draw_end = slices.outer_draw_command_count();
    let outer_count = slices.outer_layer_count();
    let all = slices.draw_commands();
    let slice_commands = |start: usize, end: usize| {
        (end > start).then(|| NodeCommands {
            node_id,
            commands: &all[start..end],
            first_index: start,
        })
    };
    if outer_count == 0 {
        if let Some(commands) = slice_commands(0, outer_draw_end) {
            levels.push(WrapperLevel {
                commands: Some(commands),
                outer: None,
            });
        }
        return levels;
    }
    let first_boundary = slices
        .outer_layer(0)
        .expect("outer_count > 0")
        .draw_boundary();
    if let Some(commands) = slice_commands(0, first_boundary) {
        levels.push(WrapperLevel {
            commands: Some(commands),
            outer: None,
        });
    }
    for index in 0..outer_count {
        let outer = slices.outer_layer(index).expect("index < outer_count");
        let start = outer.draw_boundary();
        let end = slices
            .outer_layer(index + 1)
            .map_or(outer_draw_end, |next| next.draw_boundary());
        levels.push(WrapperLevel {
            commands: slice_commands(start, end),
            outer: Some(outer),
        });
    }
    levels
}

pub(super) fn outer_draws(
    store: &mut SceneStore,
    wrapper: RecordId,
    commands: NodeCommands<'_>,
    draws: DrawTarget,
) -> OuterDraws {
    let behind = draw_nodes(
        store,
        wrapper,
        commands,
        DrawPlacement::Behind,
        draws,
        PrimitivePhase::BeforeChildren,
    );
    let mut overlay = store.lists.take();
    let node = NodeDraws {
        parent: wrapper,
        commands,
        target: draws,
    };
    append_draw_nodes(
        store,
        &node,
        (&mut overlay, &mut OwnDraws::none()),
        DrawPass::OverlayFrom(behind.iter()),
        PrimitivePhase::AfterChildren,
    );
    OuterDraws { behind, overlay }
}

pub(super) fn wrapper_bounds(level: &WrapperLevel<'_>, size: Size) -> (Rect, Option<Rect>) {
    let node_rect = Rect::from_size(size);
    let local_bounds = level
        .outer
        .map_or(node_rect, |outer| outer.layer_bounds(size));
    (
        local_bounds,
        (local_bounds != node_rect).then_some(node_rect),
    )
}

pub(super) fn assign_wrapper_head(
    store: &mut SceneStore,
    wrapper: RecordId,
    inner_layer: RecordId,
    level: &WrapperLevel<'_>,
    place: WrapperPlacement,
) {
    let inner = store.layer(inner_layer);
    let node_id = inner.node_id().expect("a wrapped layer draws for a node");
    let size = inner.node_rect().size();
    let motion_context_animated = inner.motion_context_animated();
    let own_motion_context_animated = inner.flags().contains(RecordFlags::OWN_MOTION_ANIMATED);
    let (local_bounds, node_bounds) = wrapper_bounds(level, size);
    let shaped = level
        .outer
        .and_then(|outer| shaped_outer_graphics_layer(outer, local_bounds));
    let graphics_layer = shaped.as_deref();
    let (transform_to_parent, isolation, cache_policy) = match graphics_layer {
        None => (None, IsolationReasons::default(), CachePolicy::None),
        Some(properties) => {
            let isolation = isolation_reasons(properties);
            (
                placed_transform(
                    local_bounds,
                    place.placement,
                    properties,
                    place.parent_content_offset,
                ),
                isolation,
                layer_cache_policy(properties, isolation),
            )
        }
    };
    let head = LayerHead {
        kind: HeadKind::Wrapper(node_id),
        local_bounds,
        node_bounds,
        transform_to_parent,
        content_offset: Point::default(),
        motion_context_animated,
        own_motion_context_animated,
        translated_content_context: false,
        translated_content_offset: Point::default(),
        origin_in_parent: place.placement,
        graphics_layer,
        clip_to_bounds: level.outer.is_some_and(|outer| outer.clip_to_bounds()),
        hit_test: None,
        has_origin_sinks: false,
        isolation,
        cache_policy,
    };
    assign_layer(store, wrapper, &head);
}

pub(super) fn write_wrapper_chain(
    store: &mut SceneStore,
    wrappers: &[RecordId],
    inner_layer: RecordId,
    levels: &[WrapperLevel<'_>],
    place: WrapperPlacement,
    draws: DrawTarget,
) {
    debug_assert_eq!(
        wrappers.len(),
        levels.len(),
        "each wrapper level needs a record"
    );
    let mut child = inner_layer;
    for index in (0..wrappers.len()).rev() {
        let wrapper = wrappers[index];
        let level = &levels[index];
        let level_place = if index == 0 {
            place
        } else {
            WrapperPlacement::INNER
        };
        let child_layer = store.layer(child);
        let child_transform = layer_transform_to_parent(
            child_layer.local_bounds(),
            Point::default(),
            child_layer.graphics_layer(),
        );
        store.set_content_offset(wrapper, Point::default());
        store.set_placement(child, Point::default(), Some(child_transform));
        if let Some(commands) = level.commands {
            let OuterDraws {
                mut behind,
                overlay,
            } = outer_draws(store, wrapper, commands, draws);
            behind.push(Item::child(child));
            behind.extend_from_slice(&overlay);
            store.write_items(wrapper, &behind);
            store.lists.give(behind);
            store.lists.give(overlay);
        } else {
            store.write_items(wrapper, &[Item::child(child)]);
        }
        assign_wrapper_head(store, wrapper, inner_layer, level, level_place);
        child = wrapper;
    }
}

pub(super) fn clear_wrapper_draws(store: &mut SceneStore, wrapper: RecordId, kept_child: RecordId) {
    let mut list = store.lists.take();
    list.extend_from_slice(store.items(wrapper));
    store.write_items(wrapper, &[]);
    for &item in &list {
        if item.as_child() != Some(kept_child) {
            store.remove_item(item);
        }
    }
    store.lists.give(list);
}

// The node `layer` draws for or wraps; `None` for a draw group.
#[inline]
pub(super) fn layer_identity(layer: LayerRef<'_>) -> Option<NodeId> {
    match layer.kind() {
        RecordKind::Layer | RecordKind::Leaf | RecordKind::Wrapper => layer.owner(),
        RecordKind::DrawGroup => None,
    }
}

#[inline]
pub(super) fn modifier_slices_have_origin_sinks(slices: &SlicesView<'_>) -> bool {
    slices.general().is_some_and(|general| {
        general.text_window().is_some() || general.viewport_window_rect().is_some()
    })
}

fn layer_cache_policy(layer: &GraphicsLayer, isolation: IsolationReasons) -> CachePolicy {
    if isolation.explicit_offscreen {
        CachePolicy::Offscreen
    } else if isolation.has_any() || layer_scales_or_rotates(layer) {
        CachePolicy::Auto
    } else {
        CachePolicy::None
    }
}

pub(super) fn isolation_reasons(layer: &GraphicsLayer) -> IsolationReasons {
    IsolationReasons {
        explicit_offscreen: layer.compositing_strategy == CompositingStrategy::Offscreen,
        shape_clip: layer.clip && !matches!(layer.shape, LayerShape::Rectangle),
        effect: layer.render_effect.is_some(),
        backdrop: layer.backdrop_effect.is_some(),
        group_opacity: layer.compositing_strategy != CompositingStrategy::ModulateAlpha
            && layer.alpha < 1.0,
        blend_mode: layer.blend_mode != cranpose_ui::BlendMode::SrcOver,
    }
}
