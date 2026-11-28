// The properties a record keeps beyond its fixed-size parts: a graphics
// layer, pointer handling, layer bounds and what else `LayerProps` holds.

use std::sync::Arc;

use cranpose_core::RecordId;
use cranpose_ui::{Color, GraphicsLayer, Rect, RenderEffect};
use cranpose_ui_graphics::{
    BlendMode, ColorFilter, CompositingStrategy, LayerShape, TransformOrigin, space::LayerSpace,
};

use super::{GraphicsLayerId, LayerProps, PropsId, RecordFlags, SceneStore};
use crate::graph::HitTestNode;

// The fields a layer animation changes from frame to frame: flat floats that
// leave child space facts and containment inputs alone.
#[derive(Clone, Copy, PartialEq)]
struct HotLayerFields {
    alpha: f32,
    translation: [f32; 2],
    rotation: [f32; 3],
    scale: [f32; 3],
    camera_distance: f32,
    transform_origin: TransformOrigin,
}

// The fields that stay fixed across most layer updates, including every input
// to child space facts and containment.
#[derive(PartialEq)]
struct ColdLayerFields<'a> {
    clip: bool,
    compositing_strategy: CompositingStrategy,
    blend_mode: BlendMode,
    shadow_elevation: f32,
    space: &'a Option<Arc<LayerSpace>>,
    render_effect: &'a Option<RenderEffect>,
    backdrop_effect: &'a Option<RenderEffect>,
    color_filter: &'a Option<ColorFilter>,
    shape: &'a LayerShape,
    shadow_colors: [&'a Color; 2],
}

// Parts `layer` exhaustively so a new field on `GraphicsLayer` must be placed
// in the hot or cold set here.
#[inline]
fn split_layer(layer: &GraphicsLayer) -> (HotLayerFields, ColdLayerFields<'_>) {
    let GraphicsLayer {
        alpha,
        scale,
        scale_x,
        scale_y,
        rotation_x,
        rotation_y,
        rotation_z,
        camera_distance,
        transform_origin,
        translation_x,
        translation_y,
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
    } = layer;
    (
        HotLayerFields {
            alpha: *alpha,
            translation: [*translation_x, *translation_y],
            rotation: [*rotation_z, *rotation_x, *rotation_y],
            scale: [*scale_x, *scale_y, *scale],
            camera_distance: *camera_distance,
            transform_origin: *transform_origin,
        },
        ColdLayerFields {
            clip: *clip,
            compositing_strategy: *compositing_strategy,
            blend_mode: *blend_mode,
            shadow_elevation: *shadow_elevation,
            space,
            render_effect,
            backdrop_effect,
            color_filter,
            shape,
            shadow_colors: [ambient_shadow_color, spot_shadow_color],
        },
    )
}

#[inline]
fn write_hot_fields(target: &mut GraphicsLayer, hot: HotLayerFields) {
    let HotLayerFields {
        alpha,
        translation: [translation_x, translation_y],
        rotation: [rotation_z, rotation_x, rotation_y],
        scale: [scale_x, scale_y, scale],
        camera_distance,
        transform_origin,
    } = hot;
    target.alpha = alpha;
    target.scale = scale;
    target.scale_x = scale_x;
    target.scale_y = scale_y;
    target.rotation_x = rotation_x;
    target.rotation_y = rotation_y;
    target.rotation_z = rotation_z;
    target.camera_distance = camera_distance;
    target.transform_origin = transform_origin;
    target.translation_x = translation_x;
    target.translation_y = translation_y;
}

fn write_cold_fields(target: &mut GraphicsLayer, cold: &ColdLayerFields<'_>) {
    let &ColdLayerFields {
        clip,
        compositing_strategy,
        blend_mode,
        shadow_elevation,
        space,
        render_effect,
        backdrop_effect,
        color_filter,
        shape,
        shadow_colors: [ambient_shadow_color, spot_shadow_color],
    } = cold;
    if target.space != *space {
        target.space.clone_from(space);
    }
    target.shadow_elevation = shadow_elevation;
    target.ambient_shadow_color = *ambient_shadow_color;
    target.spot_shadow_color = *spot_shadow_color;
    target.shape = *shape;
    target.clip = clip;
    target.compositing_strategy = compositing_strategy;
    target.blend_mode = blend_mode;
    if target.color_filter != *color_filter {
        target.color_filter.clone_from(color_filter);
    }
    if target.render_effect != *render_effect {
        target.render_effect.clone_from(render_effect);
    }
    if target.backdrop_effect != *backdrop_effect {
        target.backdrop_effect.clone_from(backdrop_effect);
    }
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
        match (self.warm[index].graphics_layer, layer) {
            (Some(slot), Some(layer)) => {
                let current = &mut self.graphics_layers[slot.index()];
                let (current_hot, current_cold) = split_layer(current);
                let (next_hot, next_cold) = split_layer(layer);
                if current_cold == next_cold {
                    if current_hot == next_hot {
                        return false;
                    }
                    write_hot_fields(current, next_hot);
                    return true;
                }
                self.replace_cold_graphics_layer(index, slot, layer);
                true
            }
            (Some(slot), None) => {
                self.remove_graphics_layer(index, slot);
                true
            }
            (None, Some(layer)) => {
                self.insert_graphics_layer(index, layer);
                true
            }
            (None, None) => false,
        }
    }

    #[cold]
    #[inline(never)]
    fn replace_cold_graphics_layer(
        &mut self,
        index: usize,
        slot: GraphicsLayerId,
        layer: &GraphicsLayer,
    ) {
        let current = &self.graphics_layers[slot.index()];
        let space_changed = current.space.is_some() != layer.space.is_some();
        let inputs_changed =
            super::facts::layer_inputs(current) != super::facts::layer_inputs(layer);
        if space_changed {
            super::facts::forget_children(self, index);
        }
        if inputs_changed {
            self.stale_with_parent(index);
        }
        let target = &mut self.graphics_layers[slot.index()];
        let (hot, cold) = split_layer(layer);
        write_hot_fields(target, hot);
        write_cold_fields(target, &cold);
    }

    #[cold]
    #[inline(never)]
    fn remove_graphics_layer(&mut self, index: usize, slot: GraphicsLayerId) {
        if self.graphics_layers[slot.index()].space.is_some() {
            super::facts::forget_children(self, index);
        }
        self.graphics_layers.remove(slot.index());
        self.warm[index].graphics_layer = None;
        let flags = &mut self.tree[index].flags;
        *flags = flags.without(RecordFlags::HAS_GRAPHICS_LAYER);
        self.stale_with_parent(index);
    }

    #[cold]
    #[inline(never)]
    fn insert_graphics_layer(&mut self, index: usize, layer: &GraphicsLayer) {
        if layer.space.is_some() {
            super::facts::forget_children(self, index);
        }
        let slot = GraphicsLayerId::from_index(self.graphics_layers.insert(layer.clone()));
        self.warm[index].graphics_layer = Some(slot);
        let flags = &mut self.tree[index].flags;
        *flags = flags.with(RecordFlags::HAS_GRAPHICS_LAYER);
        self.stale_with_parent(index);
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
