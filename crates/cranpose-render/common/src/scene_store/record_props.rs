// The properties a record keeps beyond its fixed-size parts: a graphics
// layer, pointer handling, layer bounds and what else `LayerProps` holds.

use cranpose_core::RecordId;
use cranpose_ui::{GraphicsLayer, Rect};

use super::{GraphicsLayerId, LayerProps, PropsId, RecordFlags, SceneStore};
use crate::graph::HitTestNode;

// Whether every field outside the flat float animating fields matches.
// Exhaustive destructuring keeps new `GraphicsLayer` fields checked here.
fn same_static_fields(current: &GraphicsLayer, next: &GraphicsLayer) -> bool {
    let GraphicsLayer {
        alpha: _,
        scale: _,
        scale_x: _,
        scale_y: _,
        rotation_x: _,
        rotation_y: _,
        rotation_z: _,
        camera_distance: _,
        transform_origin: _,
        translation_x: _,
        translation_y: _,
        space,
        shadow_elevation,
        ambient_shadow_color,
        spot_shadow_color,
        shape,
        clip,
        compositing_strategy,
        blend_mode,
        color_filter,
        render_effect,
        backdrop_effect,
    } = current;
    *space == next.space
        && *shadow_elevation == next.shadow_elevation
        && *ambient_shadow_color == next.ambient_shadow_color
        && *spot_shadow_color == next.spot_shadow_color
        && *shape == next.shape
        && *clip == next.clip
        && *compositing_strategy == next.compositing_strategy
        && *blend_mode == next.blend_mode
        && *color_filter == next.color_filter
        && *render_effect == next.render_effect
        && *backdrop_effect == next.backdrop_effect
}

// Updates the flat float fields a layer animation changes from frame to frame,
// leaving child space facts, containment inputs and refcounted payloads alone.
fn sync_animating_fields(target: &mut GraphicsLayer, next: &GraphicsLayer) -> bool {
    let same = target.alpha == next.alpha
        && target.scale == next.scale
        && target.scale_x == next.scale_x
        && target.scale_y == next.scale_y
        && target.rotation_x == next.rotation_x
        && target.rotation_y == next.rotation_y
        && target.rotation_z == next.rotation_z
        && target.camera_distance == next.camera_distance
        && target.transform_origin == next.transform_origin
        && target.translation_x == next.translation_x
        && target.translation_y == next.translation_y;
    if same {
        return false;
    }
    target.alpha = next.alpha;
    target.scale = next.scale;
    target.scale_x = next.scale_x;
    target.scale_y = next.scale_y;
    target.rotation_x = next.rotation_x;
    target.rotation_y = next.rotation_y;
    target.rotation_z = next.rotation_z;
    target.camera_distance = next.camera_distance;
    target.transform_origin = next.transform_origin;
    target.translation_x = next.translation_x;
    target.translation_y = next.translation_y;
    true
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SceneStore {
    /// The properties of `id`, when it has any.
    #[inline]
    pub fn props(&self, id: RecordId) -> Option<&LayerProps> {
        let index = id.index();
        if !self.tree[index].flags.contains(RecordFlags::HAS_PROPS) {
            return None;
        }
        self.warm[index]
            .props
            .map(|props| &self.props[props.index()])
    }

    // Removes the properties and the graphics layer of `id` for the scene
    // builder, which notes the change itself.
    pub(crate) fn strip_props(&mut self, id: RecordId) {
        let index = id.index();
        if self.warm[index].props.is_some() || self.warm[index].graphics_layer.is_some() {
            self.drop_props(index);
            super::facts::forget_children(self, index);
            self.stale_with_parent(index);
        }
    }

    // Removes the properties and the graphics layer of the record at
    // `index`.
    pub(super) fn drop_props(&mut self, index: usize) {
        if let Some(entry) = self.warm[index].props.take() {
            self.props.remove(entry.index());
        }
        if let Some(slot) = self.warm[index].graphics_layer.take() {
            self.graphics_layers.remove(slot.index());
        }
        self.tree[index].flags = self.tree[index].flags.without(
            RecordFlags::HAS_PROPS
                | RecordFlags::HAS_GRAPHICS_LAYER
                | RecordFlags::HAS_LAYER_BOUNDS,
        );
    }

    // Sets the flags that tell whether the record at `index` has properties
    // and layer bounds, from them.
    fn sync_props_flags(&mut self, index: usize) {
        let props = self.warm[index]
            .props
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
        let index = id.index();
        if !self.tree[index]
            .flags
            .contains(RecordFlags::HAS_GRAPHICS_LAYER)
        {
            return None;
        }
        self.warm[index]
            .graphics_layer
            .map(|slot| &self.graphics_layers[slot.index()])
    }

    /// Sets the graphics layer of `id`; `None` reads as the default. A record
    /// that keeps one keeps its slot. A changed layer notes a property
    /// change.
    pub fn set_graphics_layer(&mut self, id: RecordId, layer: Option<&GraphicsLayer>) {
        if self.write_graphics_layer(id, layer) {
            self.note_property_change(id);
        }
    }

    // Writes the graphics layer of `id` for the scene builder, which notes
    // the change itself; `false` when it stays.
    #[inline]
    pub(crate) fn write_graphics_layer(
        &mut self,
        id: RecordId,
        layer: Option<&GraphicsLayer>,
    ) -> bool {
        // Most records keep no graphics layer.
        (layer.is_some() || self.warm[id.index()].graphics_layer.is_some())
            && self.replace_graphics_layer(id, layer)
    }

    #[inline(never)]
    fn replace_graphics_layer(&mut self, id: RecordId, layer: Option<&GraphicsLayer>) -> bool {
        let index = id.index();
        let (slot_update, space_changed, stale) = match (self.warm[index].graphics_layer, layer) {
            (Some(slot), Some(layer)) => {
                let current = &mut self.graphics_layers[slot.index()];
                if same_static_fields(current, layer) {
                    return sync_animating_fields(current, layer);
                }
                let space_changed = current.space.is_some() != layer.space.is_some();
                let stale =
                    super::facts::layer_inputs(current) != super::facts::layer_inputs(layer);
                current.clone_from(layer);
                (None, space_changed, stale)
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
            (None, None) => return false,
        };
        if let Some(slot) = slot_update {
            self.warm[index].graphics_layer = slot;
            let flags = self.tree[index].flags;
            self.tree[index].flags = if slot.is_some() {
                flags.with(RecordFlags::HAS_GRAPHICS_LAYER)
            } else {
                flags.without(RecordFlags::HAS_GRAPHICS_LAYER)
            };
        }
        if space_changed {
            super::facts::forget_children(self, index);
        }
        if stale {
            self.stale_with_parent(index);
        }
        true
    }

    // Writes the layer bounds of `id` for the scene builder, which notes the
    // change itself; `false` when they stay.
    pub(crate) fn write_layer_bounds(&mut self, id: RecordId, bounds: Option<Rect>) -> bool {
        let bits = |bounds: Option<Rect>| {
            bounds.map(|bounds| [bounds.x, bounds.y, bounds.width, bounds.height].map(f32::to_bits))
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
        let entry = self.warm[index].props;
        let mut fresh = None;
        let props = match entry {
            Some(entry) => &mut self.props[entry.index()],
            None => fresh.insert(LayerProps::default()),
        };
        let inputs =
            |props: &LayerProps| (super::facts::props_inputs(props), props.hit_test.is_some());
        let before = inputs(props);
        edit(props);
        let after = inputs(props);
        match (entry, props.is_default(), fresh) {
            (Some(entry), true, _) => {
                self.props.remove(entry.index());
                self.warm[index].props = None;
            }
            (None, false, Some(props)) => {
                self.warm[index].props = Some(PropsId::from_index(self.props.insert(props)));
            }
            _ => {}
        }
        if self.warm[index].props.is_some() != entry.is_some() {
            self.sync_props_flags(index);
        }
        // The other flags and the facts follow from the inputs alone.
        if before == after {
            return;
        }
        self.sync_props_flags(index);
        if before.1 != after.1 {
            super::facts::forget_children(self, index);
        }
        if before.0 != after.0 {
            self.stale_with_parent(index);
        }
    }
}
