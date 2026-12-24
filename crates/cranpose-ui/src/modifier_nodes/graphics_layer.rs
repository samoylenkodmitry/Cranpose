use std::{
    cell::Cell,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::NodeId;
use cranpose_foundation::{
    DelegatableNode, InvalidationKind, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState,
};
use cranpose_ui_graphics::{ColorFilter, layer_transform::GraphicsLayerDiff};

use super::{attach_draw_observer, detach_draw_observer, hash_f32_value};
use crate::modifier::GraphicsLayer;

// Hashes which 3D role a layer has and which mesh it is drawn on: equal
// layers hash alike, and the camera and placement are left to equality.
fn hash_space<H: Hasher>(state: &mut H, space: Option<&cranpose_ui_graphics::space::LayerSpace>) {
    use cranpose_ui_graphics::space::LayerSpace;
    match space {
        None => state.write_u8(0),
        Some(LayerSpace::Scene(_)) => state.write_u8(1),
        Some(LayerSpace::Surface(surfaces)) => {
            state.write_u8(2);
            state.write_u64(surfaces.owner().mesh.id());
        }
        Some(LayerSpace::Transform(_)) => state.write_u8(3),
    }
}

fn hash_graphics_layer<H: Hasher>(state: &mut H, layer: &GraphicsLayer) {
    hash_f32_value(state, layer.alpha);
    hash_f32_value(state, layer.scale);
    hash_f32_value(state, layer.scale_x);
    hash_f32_value(state, layer.scale_y);
    hash_f32_value(state, layer.rotation_x);
    hash_f32_value(state, layer.rotation_y);
    hash_f32_value(state, layer.rotation_z);
    hash_f32_value(state, layer.camera_distance);
    hash_f32_value(state, layer.transform_origin.pivot_fraction_x);
    hash_f32_value(state, layer.transform_origin.pivot_fraction_y);
    hash_f32_value(state, layer.translation_x);
    hash_f32_value(state, layer.translation_y);
    hash_space(state, layer.space.as_deref());
    hash_f32_value(state, layer.shadow_elevation);
    hash_f32_value(state, layer.ambient_shadow_color.r());
    hash_f32_value(state, layer.ambient_shadow_color.g());
    hash_f32_value(state, layer.ambient_shadow_color.b());
    hash_f32_value(state, layer.ambient_shadow_color.a());
    hash_f32_value(state, layer.spot_shadow_color.r());
    hash_f32_value(state, layer.spot_shadow_color.g());
    hash_f32_value(state, layer.spot_shadow_color.b());
    hash_f32_value(state, layer.spot_shadow_color.a());
    match layer.shape {
        crate::modifier::LayerShape::Rectangle => {
            state.write_u8(0);
        }
        crate::modifier::LayerShape::Rounded(shape) => {
            state.write_u8(1);
            let radii = shape.radii();
            hash_f32_value(state, radii.top_left);
            hash_f32_value(state, radii.top_right);
            hash_f32_value(state, radii.bottom_right);
            hash_f32_value(state, radii.bottom_left);
        }
    }
    state.write_u8(u8::from(layer.clip));
    match &layer.color_filter {
        Some(ColorFilter::Tint(color)) => {
            state.write_u8(1);
            hash_f32_value(state, color.r());
            hash_f32_value(state, color.g());
            hash_f32_value(state, color.b());
            hash_f32_value(state, color.a());
        }
        Some(ColorFilter::Modulate(color)) => {
            state.write_u8(2);
            hash_f32_value(state, color.r());
            hash_f32_value(state, color.g());
            hash_f32_value(state, color.b());
            hash_f32_value(state, color.a());
        }
        Some(ColorFilter::Matrix(matrix)) => {
            state.write_u8(3);
            for &value in matrix.iter() {
                hash_f32_value(state, value);
            }
        }
        None => state.write_u8(0),
    }
    state.write_u8(u8::from(layer.render_effect.is_some()));
    state.write_u8(u8::from(layer.backdrop_effect.is_some()));
    std::mem::discriminant(&layer.compositing_strategy).hash(state);
    layer.blend_mode.hash(state);
}

// Where the content of a layer shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LayerContent {
    // Where layout put it.
    InPlace,
    // On meshes that stand in the frame of the node.
    OnMesh,
}

pub(crate) struct GraphicsLayerNode {
    layer: GraphicsLayer,
    content: LayerContent,
    layer_resolver: Option<Rc<dyn Fn() -> GraphicsLayer>>,
    node_id: Rc<Cell<Option<NodeId>>>,
    state: NodeState,
}

impl GraphicsLayerNode {
    pub(crate) fn new(layer: GraphicsLayer) -> Self {
        Self {
            layer,
            content: LayerContent::InPlace,
            layer_resolver: None,
            node_id: Rc::new(Cell::new(None)),
            state: NodeState::new(),
        }
    }

    pub(crate) fn new_lazy(layer_resolver: Rc<dyn Fn() -> GraphicsLayer>) -> Self {
        Self {
            layer: GraphicsLayer::default(),
            content: LayerContent::InPlace,
            layer_resolver: Some(layer_resolver),
            node_id: Rc::new(Cell::new(None)),
            state: NodeState::new(),
        }
    }

    pub(crate) fn content(&self) -> LayerContent {
        self.content
    }

    #[cfg(test)]
    pub(crate) fn layer(&self) -> GraphicsLayer {
        if let Some(resolve) = self.layer_resolver(0) {
            resolve()
        } else {
            self.layer.clone()
        }
    }

    pub(crate) fn layer_snapshot(&self) -> GraphicsLayer {
        self.layer.clone()
    }

    pub(crate) fn layer_resolver(
        &self,
        modifier_index: usize,
    ) -> Option<Rc<dyn Fn() -> GraphicsLayer>> {
        self.layer_resolver.as_ref().map(|resolve| {
            let resolve = Rc::clone(resolve);
            let node_id = Rc::clone(&self.node_id);
            Rc::new(move || {
                if let Some(node_id) = node_id.get() {
                    let scope = crate::render_state::DrawObservationScope::layer_properties(
                        node_id,
                        modifier_index,
                    );
                    crate::render_state::observe_draw_reads(scope, || resolve())
                } else {
                    resolve()
                }
            }) as Rc<dyn Fn() -> GraphicsLayer>
        })
    }

    fn set_static(&mut self, layer: GraphicsLayer) {
        let diff = if self.layer_resolver.is_some() {
            GraphicsLayerDiff::Full
        } else {
            self.layer.diff_kind(&layer)
        };
        match diff {
            GraphicsLayerDiff::Unchanged => {}
            GraphicsLayerDiff::AnimatingOnly => {
                self.layer.copy_animating_fields_from(&layer);
                if let Some(node_id) = self.node_id.get() {
                    crate::render_state::draw_observation::schedule_layer_property_repass(node_id);
                }
            }
            GraphicsLayerDiff::Full => {
                self.layer = layer;
                self.layer_resolver = None;
                if let Some(node_id) = self.node_id.get() {
                    crate::render_state::schedule_draw_repass(node_id);
                }
            }
        }
    }

    fn set_content(&mut self, content: LayerContent) {
        if std::mem::replace(&mut self.content, content) != content {
            self.place_again();
        }
    }

    // The measure of a node places content that breaks its constraints by
    // where the content shows.
    fn place_again(&self) {
        if let Some(node_id) = self.node_id.get() {
            crate::render_state::schedule_measure_repass(node_id);
        }
    }

    pub(crate) fn set_lazy(&mut self, layer_resolver: Rc<dyn Fn() -> GraphicsLayer>) {
        let changed = self
            .layer_resolver
            .as_ref()
            .is_none_or(|current| !Rc::ptr_eq(current, &layer_resolver));
        self.layer_resolver = Some(layer_resolver);
        if changed && let Some(node_id) = self.node_id.get() {
            crate::render_state::schedule_draw_repass(node_id);
        }
    }
}

impl DelegatableNode for GraphicsLayerNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for GraphicsLayerNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        attach_draw_observer(&self.node_id, context);
        if self.content == LayerContent::OnMesh {
            context.invalidate(InvalidationKind::Layout);
        }
    }

    fn on_detach(&mut self) {
        if self.content == LayerContent::OnMesh {
            self.place_again();
        }
        detach_draw_observer(&self.node_id);
    }
}

impl std::fmt::Debug for GraphicsLayerNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphicsLayerNode")
            .field("layer", &self.layer)
            .field("lazy", &self.layer_resolver.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GraphicsLayerElement {
    layer: GraphicsLayer,
}

impl GraphicsLayerElement {
    pub(crate) fn new(layer: GraphicsLayer) -> Self {
        Self { layer }
    }
}

impl Hash for GraphicsLayerElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_graphics_layer(state, &self.layer);
    }
}

impl ModifierNodeElement for GraphicsLayerElement {
    type Node = GraphicsLayerNode;

    fn create(&self) -> Self::Node {
        GraphicsLayerNode::new(self.layer.clone())
    }

    fn update(&self, node: &mut Self::Node) {
        node.set_static(self.layer.clone());
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::DRAW
    }

    fn auto_invalidate_on_update(&self) -> bool {
        false
    }
}

#[derive(Clone)]
pub(crate) struct LazyGraphicsLayerElement {
    layer_resolver: Rc<dyn Fn() -> GraphicsLayer>,
    content: LayerContent,
}

impl LazyGraphicsLayerElement {
    pub(crate) fn new(layer_resolver: Rc<dyn Fn() -> GraphicsLayer>) -> Self {
        Self {
            layer_resolver,
            content: LayerContent::InPlace,
        }
    }

    pub(crate) fn on_mesh(layer_resolver: Rc<dyn Fn() -> GraphicsLayer>) -> Self {
        Self {
            layer_resolver,
            content: LayerContent::OnMesh,
        }
    }
}

impl std::fmt::Debug for LazyGraphicsLayerElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LazyGraphicsLayerElement")
            .field("resolver", &"<closure>")
            .finish()
    }
}

impl PartialEq for LazyGraphicsLayerElement {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.layer_resolver, &other.layer_resolver)
    }
}

impl Eq for LazyGraphicsLayerElement {}

impl Hash for LazyGraphicsLayerElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let ptr = Rc::as_ptr(&self.layer_resolver) as *const ();
        ptr.hash(state);
    }
}

impl ModifierNodeElement for LazyGraphicsLayerElement {
    type Node = GraphicsLayerNode;

    fn create(&self) -> Self::Node {
        GraphicsLayerNode {
            content: self.content,
            ..GraphicsLayerNode::new_lazy(Rc::clone(&self.layer_resolver))
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.set_content(self.content);
        node.set_lazy(Rc::clone(&self.layer_resolver));
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::DRAW
    }

    fn always_update(&self) -> bool {
        true
    }

    fn auto_invalidate_on_update(&self) -> bool {
        false
    }
}
