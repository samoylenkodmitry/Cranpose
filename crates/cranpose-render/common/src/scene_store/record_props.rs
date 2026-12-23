// The properties a record keeps beyond its fixed-size parts: a graphics
// layer, pointer handling, layer bounds and what else `LayerProps` holds.

use cranpose_core::RecordId;
use cranpose_ui::{GraphicsLayer, Rect};
use cranpose_ui_graphics::layer_transform::GraphicsLayerDiff;

use super::{GraphicsLayerId, LayerProps, PropsId, RecordFlags, SceneStore};
use crate::{graph::HitTestNode, layer_composition::local_content_layer_for};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GraphicsLayerWrite {
    Unchanged,
    AnimatingOnly { local_content_unchanged: bool },
    Full,
}

impl GraphicsLayerWrite {
    pub(crate) fn changed(self) -> bool {
        !matches!(self, Self::Unchanged)
    }

    pub(super) fn preserves_local_content(self) -> bool {
        matches!(
            self,
            Self::Unchanged
                | Self::AnimatingOnly {
                    local_content_unchanged: true,
                }
        )
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SceneStore {
    #[inline]
    fn record_map_key(index: usize) -> u32 {
        u32::try_from(index).expect("scene record index fits in u32")
    }

    #[inline]
    pub(super) fn props_id(&self, index: usize) -> Option<PropsId> {
        if !self.tree[index].flags.contains(RecordFlags::HAS_PROPS) {
            return None;
        }
        self.record_props.get(&Self::record_map_key(index)).copied()
    }

    #[inline]
    fn graphics_layer_id(&self, index: usize) -> Option<GraphicsLayerId> {
        if !self.tree[index]
            .flags
            .contains(RecordFlags::HAS_GRAPHICS_LAYER)
        {
            return None;
        }
        self.held_graphics_layer_id(index)
    }

    // Out of line: most records hold no graphics layer, and every walk asks
    // each of them.
    #[inline(never)]
    fn held_graphics_layer_id(&self, index: usize) -> Option<GraphicsLayerId> {
        self.record_graphics_layers
            .get(&Self::record_map_key(index))
            .copied()
    }

    /// The properties of `id`, when it has any.
    #[inline]
    pub fn props(&self, id: RecordId) -> Option<&LayerProps> {
        self.props_id(id.index())
            .map(|props| &self.props[props.index()])
    }

    // Removes the properties and the graphics layer of `id` for the scene
    // builder, which notes the change itself.
    pub(crate) fn strip_props(&mut self, id: RecordId) {
        let index = id.index();
        let flags = self.tree[index].flags;
        if flags.contains(RecordFlags::HAS_PROPS) || flags.contains(RecordFlags::HAS_GRAPHICS_LAYER)
        {
            self.drop_props(index);
            super::facts::forget_children(self, index);
            self.stale_with_parent(index);
        }
    }

    // Removes the properties and the graphics layer of the record at
    // `index`.
    pub(super) fn drop_props(&mut self, index: usize) {
        let flags = self.tree[index].flags;
        let key = Self::record_map_key(index);
        if flags.contains(RecordFlags::HAS_PROPS)
            && let Some(entry) = self.record_props.remove(&key)
        {
            self.props.remove(entry.index());
        }
        if flags.contains(RecordFlags::HAS_GRAPHICS_LAYER)
            && let Some(slot) = self.record_graphics_layers.remove(&key)
        {
            self.space_layers -= u32::from(self.graphics_layers[slot.index()].space.is_some());
            self.graphics_layers.remove(slot.index());
        }
        self.tree[index].flags = flags.without(
            RecordFlags::HAS_PROPS
                | RecordFlags::HAS_GRAPHICS_LAYER
                | RecordFlags::HAS_LAYER_BOUNDS,
        );
    }

    // Sets the flags that tell whether the record at `index` has properties
    // and layer bounds, from them.
    fn sync_props_flags(&mut self, index: usize) {
        let props = self
            .record_props
            .get(&Self::record_map_key(index))
            .map(|entry| &self.props[entry.index()]);
        let bounds = props.is_some_and(|props| props.layer_bounds.is_some());
        let flags = self.tree[index]
            .flags
            .without(RecordFlags::HAS_PROPS | RecordFlags::HAS_LAYER_BOUNDS);
        let flags = if props.is_some() {
            flags.with(RecordFlags::HAS_PROPS)
        } else {
            flags
        };
        self.tree[index].flags = if bounds {
            flags.with(RecordFlags::HAS_LAYER_BOUNDS)
        } else {
            flags
        };
    }

    /// The graphics layer set on `id`, `None` when it reads as the default.
    #[inline]
    pub fn graphics_layer(&self, id: RecordId) -> Option<&GraphicsLayer> {
        self.graphics_layer_id(id.index())
            .map(|slot| &self.graphics_layers[slot.index()])
    }

    // Whether a graphics layer of the store lies in 3D.
    #[inline]
    pub(crate) fn holds_space(&self) -> bool {
        self.space_layers != 0
    }

    // Whether the graphics layer of `id` lies in 3D: never while no layer of
    // the store does, which the store reads without a look at `id`.
    #[inline]
    pub(crate) fn in_space(&self, id: RecordId) -> bool {
        self.holds_space()
            && self
                .graphics_layer(id)
                .is_some_and(|layer| layer.space.is_some())
    }

    /// Sets the graphics layer of `id`; `None` reads as the default. A record
    /// that keeps one keeps its slot. A changed layer notes a property
    /// change.
    pub fn set_graphics_layer(&mut self, id: RecordId, layer: Option<&GraphicsLayer>) {
        let index = id.index();
        let prev_rev = self.tree[index].subtree_rev;
        let write = self.write_graphics_layer(id, layer);
        if write.changed() {
            let next_rev = self.update();
            let keep_content_hash = write.preserves_local_content() && prev_rev != next_rev;
            self.note_property_change(id);
            if keep_content_hash {
                let effect = super::content_hash::hash_optional_render_effect(
                    self.graphics_layer(id)
                        .and_then(|layer| layer.render_effect.as_ref()),
                );
                self.hashes
                    .advance_composite_only(index, prev_rev, next_rev, || effect);
            }
        }
    }

    // Writes the graphics layer of `id` for the scene builder, which notes
    // the change itself.
    #[inline]
    pub(crate) fn write_graphics_layer(
        &mut self,
        id: RecordId,
        layer: Option<&GraphicsLayer>,
    ) -> GraphicsLayerWrite {
        // Most records keep no graphics layer; test the hot flag before
        // touching the cold `warm` table.
        if layer.is_none()
            && !self.tree[id.index()]
                .flags
                .contains(RecordFlags::HAS_GRAPHICS_LAYER)
        {
            return GraphicsLayerWrite::Unchanged;
        }
        self.replace_graphics_layer(id, layer)
    }

    #[inline(never)]
    fn replace_graphics_layer(
        &mut self,
        id: RecordId,
        layer: Option<&GraphicsLayer>,
    ) -> GraphicsLayerWrite {
        let index = id.index();
        let (slot_update, space_changed, stale) = match (self.graphics_layer_id(index), layer) {
            (Some(slot), Some(layer)) => {
                let current = &mut self.graphics_layers[slot.index()];
                match current.diff_kind(layer) {
                    GraphicsLayerDiff::Unchanged => return GraphicsLayerWrite::Unchanged,
                    GraphicsLayerDiff::AnimatingOnly => {
                        let local_content_unchanged =
                            local_content_layer_for(current).alpha.to_bits()
                                == local_content_layer_for(layer).alpha.to_bits();
                        current.copy_animating_fields_from(layer);
                        return GraphicsLayerWrite::AnimatingOnly {
                            local_content_unchanged,
                        };
                    }
                    GraphicsLayerDiff::Full => {
                        let space_changed = current.space.is_some() != layer.space.is_some();
                        let stale = super::facts::layer_inputs(current)
                            != super::facts::layer_inputs(layer);
                        current.clone_from(layer);
                        (None, space_changed, stale)
                    }
                }
            }
            (Some(slot), None) => {
                let space_changed = self.graphics_layers[slot.index()].space.is_some();
                self.graphics_layers.remove(slot.index());
                (Some(None), space_changed, true)
            }
            (None, Some(layer)) => {
                let slot = GraphicsLayerId::from_index(self.graphics_layers.insert(layer.clone()));
                (Some(Some(slot)), layer.space.is_some(), true)
            }
            (None, None) => return GraphicsLayerWrite::Unchanged,
        };
        if space_changed {
            if layer.is_some_and(|layer| layer.space.is_some()) {
                self.space_layers += 1;
            } else {
                self.space_layers -= 1;
            }
        }
        if let Some(slot) = slot_update {
            let key = Self::record_map_key(index);
            let flags = self.tree[index].flags;
            self.tree[index].flags = match slot {
                Some(slot) => {
                    self.record_graphics_layers.insert(key, slot);
                    flags.with(RecordFlags::HAS_GRAPHICS_LAYER)
                }
                None => {
                    self.record_graphics_layers.remove(&key);
                    flags.without(RecordFlags::HAS_GRAPHICS_LAYER)
                }
            };
        }
        #[cfg(feature = "window-damage")]
        let forget_children = space_changed || slot_update.is_some();
        #[cfg(not(feature = "window-damage"))]
        let forget_children = space_changed;
        if forget_children {
            super::facts::forget_children(self, index);
        }
        if stale {
            self.stale_with_parent(index);
        }
        GraphicsLayerWrite::Full
    }

    // Writes the layer bounds of `id` for the scene builder, which notes the
    // change itself; `false` when they stay.
    pub(crate) fn write_layer_bounds(&mut self, id: RecordId, bounds: Option<Rect>) -> bool {
        let bits = |bounds: Option<Rect>| {
            bounds.map(|b| {
                [
                    b.x.to_bits(),
                    b.y.to_bits(),
                    b.width.to_bits(),
                    b.height.to_bits(),
                ]
            })
        };
        let changed = bits(self.props(id).and_then(|props| props.layer_bounds)) != bits(bounds);
        if changed {
            self.edit_props(id, |props| props.layer_bounds = bounds);
        }
        changed
    }

    /// Sets the pointer handling of `id`: `None` when it has none. What the
    /// record draws stays.
    pub fn set_hit_test(&mut self, id: RecordId, hit_test: Option<HitTestNode>) {
        if hit_test.is_some() || self.props(id).is_some_and(|props| props.hit_test.is_some()) {
            self.edit_props(id, |props| props.hit_test = hit_test);
        }
    }

    // Changes the properties of `id` with `edit`, starting from defaults
    // when it has none, for the scene builder, which notes the change
    // itself. Properties left at their defaults go.
    pub(crate) fn edit_props(&mut self, id: RecordId, edit: impl FnOnce(&mut LayerProps)) {
        let index = id.index();
        let entry = self.props_id(index);
        let mut fresh = None;
        let props = match entry {
            Some(entry) => &mut self.props[entry.index()],
            None => fresh.insert(LayerProps::default()),
        };
        #[cfg(feature = "window-damage")]
        let inputs = |props: &LayerProps| {
            (
                super::facts::props_inputs(props),
                props.hit_test.is_some(),
                super::facts::isolation_active(props.isolation),
            )
        };
        #[cfg(not(feature = "window-damage"))]
        let inputs =
            |props: &LayerProps| (super::facts::props_inputs(props), props.hit_test.is_some());
        let before = inputs(props);
        edit(props);
        let after = inputs(props);
        let key = Self::record_map_key(index);
        let presence_changed = match (entry, props.is_default(), fresh) {
            (Some(entry), true, _) => {
                self.props.remove(entry.index());
                self.record_props.remove(&key);
                true
            }
            (None, false, Some(props)) => {
                self.record_props
                    .insert(key, PropsId::from_index(self.props.insert(props)));
                true
            }
            _ => false,
        };
        if presence_changed {
            self.sync_props_flags(index);
        }
        // The other flags and the facts follow from the inputs alone.
        if before == after {
            return;
        }
        self.sync_props_flags(index);
        #[cfg(feature = "window-damage")]
        let children_changed = before.1 != after.1 || before.2 != after.2;
        #[cfg(not(feature = "window-damage"))]
        let children_changed = before.1 != after.1;
        if children_changed {
            super::facts::forget_children(self, index);
        }
        if before.0 != after.0 {
            self.stale_with_parent(index);
        }
    }
}
