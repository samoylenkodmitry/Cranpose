// The head of a layer record, as the scene builder works it out for a node,
// a wrapper or a draw group, and its write into the store in one call.

use std::rc::Rc;

use cranpose_core::{NodeId, RecordId};
use cranpose_ui::{GraphicsLayer, ModifierNodeSlices, Point, Rect};

use super::{LayerProps, RecordFlags, RecordKind, SceneStore};
use crate::graph::{
    CachePolicy, HitTestNode, IsolationReasons, PrimitivePhase, ProjectiveTransform,
};

#[derive(Clone, Copy)]
pub(crate) enum HeadKind {
    Node(NodeId),
    Wrapper(NodeId),
    Group { node: NodeId, phase: PrimitivePhase },
}

impl HeadKind {
    pub(crate) fn record(self) -> (RecordKind, NodeId) {
        match self {
            Self::Node(node) => (RecordKind::Layer, node),
            Self::Wrapper(node) => (RecordKind::Wrapper, node),
            Self::Group { node, .. } => (RecordKind::DrawGroup, node),
        }
    }
}

// The head lends the record's graphics layer and pointer handling from
// their owners. The store copies a layer only when it changed.
pub(crate) struct LayerHead<'a> {
    pub(crate) kind: HeadKind,
    pub(crate) local_bounds: Rect,
    pub(crate) node_bounds: Option<Rect>,
    pub(crate) transform_to_parent: Option<ProjectiveTransform>,
    pub(crate) content_offset: Point,
    pub(crate) motion_context_animated: bool,
    pub(crate) own_motion_context_animated: bool,
    pub(crate) translated_content_context: bool,
    pub(crate) translated_content_offset: Point,
    pub(crate) origin_in_parent: Point,
    pub(crate) graphics_layer: Option<&'a GraphicsLayer>,
    pub(crate) clip_to_bounds: bool,
    // The slices whose pointer inputs hit-test the layer; `None` for a
    // layer that takes no hit.
    pub(crate) hit_test: Option<&'a Rc<ModifierNodeSlices>>,
    pub(crate) has_origin_sinks: bool,
    pub(crate) isolation: IsolationReasons,
    pub(crate) cache_policy: CachePolicy,
}

fn flag_if(on: bool, flag: RecordFlags) -> RecordFlags {
    if on { flag } else { RecordFlags::default() }
}

impl LayerHead<'_> {
    #[inline]
    fn layer_bounds(&self) -> Option<Rect> {
        self.node_bounds.map(|_| self.local_bounds)
    }

    #[inline]
    fn apply_props(&self, props: &mut LayerProps) {
        props.layer_bounds = self.layer_bounds();
        props.translated_content_offset = self.translated_content_offset;
        props.hit_test = self.hit_test.map(|handlers| HitTestNode {
            handlers: Rc::clone(handlers),
        });
        props.isolation = self.isolation;
        props.cache_policy = self.cache_policy;
    }

    #[inline]
    fn record_flags(&self) -> RecordFlags {
        let after_children = matches!(
            self.kind,
            HeadKind::Group {
                phase: PrimitivePhase::AfterChildren,
                ..
            }
        );
        flag_if(self.clip_to_bounds, RecordFlags::CLIP_TO_BOUNDS)
            | flag_if(self.motion_context_animated, RecordFlags::MOTION_ANIMATED)
            | flag_if(
                self.own_motion_context_animated,
                RecordFlags::OWN_MOTION_ANIMATED,
            )
            | flag_if(
                self.translated_content_context,
                RecordFlags::TRANSLATED_CONTENT,
            )
            | flag_if(after_children, RecordFlags::AFTER_CHILDREN)
            | flag_if(self.has_origin_sinks, RecordFlags::ORIGIN_SINKS)
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SceneStore {
    // Writes `head` into a newly inserted `record` whose defaults are empty
    // and whose revisions and `REACH_STALE` flag were already set by `insert`.
    pub(crate) fn write_fresh_head(&mut self, record: RecordId, head: &LayerHead<'_>) {
        let index = record.index();
        let (record_kind, node) = head.kind.record();
        debug_assert_eq!(
            self.tree[index].kind, record_kind,
            "fresh record kind matches head"
        );
        debug_assert_eq!(
            self.node(record),
            Some(node),
            "fresh record node matches head"
        );
        debug_assert!(self.props(record).is_none(), "fresh record has no props");
        debug_assert!(
            self.graphics_layer(record).is_none(),
            "fresh record has no graphics layer"
        );
        let size = head.node_bounds.unwrap_or(head.local_bounds);
        self.geo[index].size = [size.width, size.height];
        if head.transform_to_parent.is_some() {
            self.set_placement(record, head.origin_in_parent, head.transform_to_parent);
        } else {
            self.geo[index].placement = [head.origin_in_parent.x, head.origin_in_parent.y];
        }
        if head.content_offset.x.to_bits() != 0 || head.content_offset.y.to_bits() != 0 {
            self.set_content_offset(record, head.content_offset);
        }
        if head.graphics_layer.is_some() {
            self.write_graphics_layer(record, head.graphics_layer);
        }
        let props = (
            head.layer_bounds(),
            head.translated_content_offset,
            head.hit_test,
        );
        if !props_stay(None, props, (head.isolation, head.cache_policy)) {
            self.edit_props(record, |entry| head.apply_props(entry));
        }
        let flags = head.record_flags();
        if flags != RecordFlags::default() {
            self.tree[index].flags = self.tree[index].flags.with(flags);
        }
    }

    // Writes `head` as the head of `record` and notes a property change,
    // unless the head stayed and the update already noted a change of the
    // record.
    pub(crate) fn write_head(&mut self, record: RecordId, head: &LayerHead<'_>) {
        let index = record.index();
        let prev_rev = self.tree[index].subtree_rev;
        let (record_kind, node) = head.kind.record();
        if self.node(record) != Some(node) {
            // A record that draws for another node starts a new run of changes.
            self.strip_props(record);
        }
        let mut content_inputs_changed = self.set_kind(record, record_kind, Some(node));
        content_inputs_changed |= self.set_content_offset(record, head.content_offset);
        let size = head.node_bounds.unwrap_or(head.local_bounds);
        content_inputs_changed |= self.write_size(record, size.width, size.height);
        let placed_changed =
            self.set_placement(record, head.origin_in_parent, head.transform_to_parent);
        let layer_write = self.write_graphics_layer(record, head.graphics_layer);
        let props = (
            head.layer_bounds(),
            head.translated_content_offset,
            head.hit_test,
        );
        if !props_stay(
            self.props(record),
            props,
            (head.isolation, head.cache_policy),
        ) {
            self.edit_props(record, |entry| head.apply_props(entry));
            content_inputs_changed = true;
        }
        content_inputs_changed |= self.write_flags(record, head.record_flags());
        let changed = content_inputs_changed || placed_changed || layer_write.changed();
        // A head that stayed adds nothing to a change the update already
        // noted for the record, as a redraw of its draws notes.
        if changed || self.content_rev(record) != self.update() {
            let keep_content_hash = !content_inputs_changed
                && layer_write.preserves_local_content()
                && prev_rev != self.update();
            self.note_property_change(record);
            if keep_content_hash {
                let effect = super::content_hash::hash_optional_render_effect(
                    self.graphics_layer(record)
                        .and_then(|layer| layer.render_effect.as_ref()),
                );
                let next_rev = self.update();
                self.hashes
                    .advance_composite_only(index, prev_rev, next_rev, || effect);
            }
        }
    }
}

// Whether `props`, or the defaults for `None`, already hold the head's
// layer bounds, translated content offset, pointer handling, isolation and
// cache policy. Pointer handling stays while it shares its slices.
fn props_stay(
    props: Option<&LayerProps>,
    (layer_bounds, offset, hit_test): (Option<Rect>, Point, Option<&Rc<ModifierNodeSlices>>),
    (isolation, cache_policy): (IsolationReasons, CachePolicy),
) -> bool {
    let bits = |rect: Option<Rect>| {
        rect.map(|r| {
            [
                r.x.to_bits(),
                r.y.to_bits(),
                r.width.to_bits(),
                r.height.to_bits(),
            ]
        })
    };
    let Some(props) = props else {
        return layer_bounds.is_none()
            && super::records::same_pair([offset.x, offset.y], [0.0; 2])
            && hit_test.is_none()
            && isolation == IsolationReasons::default()
            && cache_policy == CachePolicy::default();
    };
    let held = props.translated_content_offset;
    bits(props.layer_bounds) == bits(layer_bounds)
        && super::records::same_pair([held.x, held.y], [offset.x, offset.y])
        && match (&props.hit_test, hit_test) {
            (Some(held), Some(handlers)) => Rc::ptr_eq(&held.handlers, handlers),
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        }
        && props.isolation == isolation
        && props.cache_policy == cache_policy
}
