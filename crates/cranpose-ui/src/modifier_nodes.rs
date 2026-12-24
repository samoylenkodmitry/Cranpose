use std::{
    cell::Cell,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::NodeId;
use cranpose_foundation::{
    Constraints, DelegatableNode, DrawModifierNode, InvalidationKind, LayoutModifierNode,
    Measurable, ModifierNode, ModifierNodeContext, ModifierNodeElement, NodeCapabilities,
    NodeState, PointerEvent, PointerInputNode, Size,
};
use cranpose_ui_graphics::{DrawScope, DrawScopeDefault, PointerIcon};

mod alignment;
mod background;
pub(crate) mod clickable;
mod clip;
mod draw_command;
mod fill;
mod graphics_layer;
mod intrinsic_size;
mod offset;
mod padding;
mod size;
mod weight;

pub(crate) use alignment::AlignmentElement;
pub use background::{BackgroundElement, CornerShapeElement};
pub use clickable::{ClickableElement, ClickableNode};
pub(crate) use clip::ClipToBoundsElement;
pub(crate) use draw_command::{DrawCommandElement, DrawCommandNode, DrawPhase};
pub use fill::{FillDirection, FillElement};
pub(crate) use graphics_layer::{
    GraphicsLayerElement, GraphicsLayerNode, LayerContent, LazyGraphicsLayerElement,
};
pub(crate) use intrinsic_size::IntrinsicSizeElement;
pub use offset::{FractionalOffsetElement, OffsetElement};
pub use padding::PaddingElement;
pub(crate) use padding::device_padding;
pub use size::SizeElement;
pub(crate) use weight::WeightElement;

use crate::{
    draw_block::{DrawBlock, same_value},
    modifier::{Brush, RoundedCornerShape},
};

fn hash_f32_value<H: Hasher>(state: &mut H, value: f32) {
    state.write_u32(value.to_bits());
}

/// Whether any modifier node on this thread publishes window coordinates
/// (`WindowRectReporterNode`, `SelectableTextNode`, or `TextFieldModifierNode`).
/// While false, scene lowering skips propagating ancestor window transforms.
pub fn window_geometry_sinks_in_use() -> bool {
    crate::thread_state::cells(|cells| cells.window_geometry_sinks.get()) > 0
}

pub(crate) struct WindowGeometrySinkLease(());

impl WindowGeometrySinkLease {
    pub(crate) fn acquire() -> Self {
        crate::thread_state::cells(|cells| {
            cells
                .window_geometry_sinks
                .set(cells.window_geometry_sinks.get() + 1);
        });
        Self(())
    }
}

impl Drop for WindowGeometrySinkLease {
    fn drop(&mut self) {
        crate::thread_state::cells(|cells| {
            cells
                .window_geometry_sinks
                .set(cells.window_geometry_sinks.get().saturating_sub(1));
        });
    }
}

macro_rules! impl_layout_modifier_node {
    ($ty:ty) => {
        impl ModifierNode for $ty {
            fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
                Some(self)
            }

            fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
                Some(self)
            }
        }
    };
    ($ty:ty, invalidate = $invalidation:expr) => {
        impl ModifierNode for $ty {
            fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
                context.invalidate($invalidation);
            }

            fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
                Some(self)
            }

            fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
                Some(self)
            }
        }
    };
}
pub(crate) use impl_layout_modifier_node;

macro_rules! impl_draw_modifier_node {
    ($ty:ty) => {
        impl ModifierNode for $ty {
            fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
                context.invalidate(InvalidationKind::Draw);
            }

            fn as_draw_node(&self) -> Option<&dyn DrawModifierNode> {
                Some(self)
            }

            fn as_draw_node_mut(&mut self) -> Option<&mut dyn DrawModifierNode> {
                Some(self)
            }
        }

        impl DrawModifierNode for $ty {}
    };
}

macro_rules! impl_sink_reporter_element {
    ($element:ty, $node:ty) => {
        impl ModifierNodeElement for $element {
            type Node = $node;

            fn create(&self) -> Self::Node {
                <$node>::new(self.sink.clone())
            }

            fn update(&self, node: &mut Self::Node) {
                node.sink = self.sink.clone();
            }

            fn capabilities(&self) -> NodeCapabilities {
                NodeCapabilities::LAYOUT
            }
        }
    };
}

fn measure_pass_through(
    measurable: &dyn Measurable,
    constraints: Constraints,
    offset: impl FnOnce(Size) -> (f32, f32),
) -> cranpose_ui_layout::LayoutModifierMeasureResult {
    let placeable = measurable.measure(constraints);
    let size = Size {
        width: placeable.width(),
        height: placeable.height(),
    };
    let (x, y) = offset(size);
    cranpose_ui_layout::LayoutModifierMeasureResult::new(size, x, y)
}

fn attach_draw_observer(
    node_id_cell: &Cell<Option<NodeId>>,
    context: &mut dyn ModifierNodeContext,
) {
    node_id_cell.set(context.node_id());
    context.invalidate(InvalidationKind::Draw);
}

fn detach_draw_observer(node_id_cell: &Cell<Option<NodeId>>) {
    if let Some(node_id) = node_id_cell.replace(None) {
        crate::render_state::clear_draw_observations([node_id]);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BorderElement {
    width: f32,
    brush: Brush,
    shape: RoundedCornerShape,
}

impl BorderElement {
    pub(crate) fn new(width: f32, brush: Brush, shape: RoundedCornerShape) -> Self {
        Self {
            width,
            brush,
            shape,
        }
    }

    // The border strokes over the content.
    fn block(&self) -> Rc<dyn DrawBlock> {
        Rc::new(self.clone())
    }
}

impl DrawBlock for BorderElement {
    fn record(&self, scope: &mut DrawScopeDefault) {
        let Self {
            width,
            ref brush,
            shape,
        } = *self;
        let size = scope.size();
        if width <= 0.0 || size.width <= 0.0 || size.height <= 0.0 {
            return;
        }
        let radii = shape.resolve(size.width, size.height);
        let half = width / 2.0;
        if width * 2.0 >= size.width.min(size.height) {
            // A stroke as thick as half the node covers all of it.
            scope.draw_round_rect(brush.clone(), radii);
            return;
        }
        let inset = |radius: f32| (radius - half).max(0.0);
        scope.draw_round_rect_at_stroked(
            cranpose_ui_graphics::Rect {
                x: half,
                y: half,
                width: size.width - width,
                height: size.height - width,
            },
            brush.clone(),
            cranpose_ui_graphics::CornerRadii {
                top_left: inset(radii.top_left),
                top_right: inset(radii.top_right),
                bottom_right: inset(radii.bottom_right),
                bottom_left: inset(radii.bottom_left),
            },
            cranpose_ui_graphics::Stroke::new(width),
        );
    }

    fn same_as(&self, other: &dyn DrawBlock) -> bool {
        same_value(self, other)
    }
}

impl Hash for BorderElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_f32_value(state, self.width);
        std::mem::discriminant(&self.brush).hash(state);
        if let Brush::Solid(color) = self.brush {
            hash_f32_value(state, color.0);
            hash_f32_value(state, color.1);
            hash_f32_value(state, color.2);
            hash_f32_value(state, color.3);
        }
        let radii = self.shape.radii();
        hash_f32_value(state, radii.top_left);
        hash_f32_value(state, radii.top_right);
        hash_f32_value(state, radii.bottom_right);
        hash_f32_value(state, radii.bottom_left);
    }
}

impl ModifierNodeElement for BorderElement {
    type Node = DrawCommandNode;

    fn create(&self) -> Self::Node {
        DrawCommandNode::of_block(DrawPhase::Overlay, self.block())
    }

    fn update(&self, node: &mut Self::Node) {
        node.set_block(DrawPhase::Overlay, self.block());
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::DRAW
    }
}

#[derive(Debug)]
pub(crate) struct PointerIconNode {
    icon: PointerIcon,
    state: NodeState,
}

impl PointerIconNode {
    pub(crate) fn new(icon: PointerIcon) -> Self {
        Self {
            icon,
            state: NodeState::new(),
        }
    }

    pub(crate) fn icon(&self) -> &PointerIcon {
        &self.icon
    }
}

impl DelegatableNode for PointerIconNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for PointerIconNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        context.invalidate(InvalidationKind::PointerInput);
    }

    fn as_pointer_input_node(&self) -> Option<&dyn PointerInputNode> {
        Some(self)
    }

    fn as_pointer_input_node_mut(&mut self) -> Option<&mut dyn PointerInputNode> {
        Some(self)
    }
}

impl PointerInputNode for PointerIconNode {
    fn on_pointer_event(
        &mut self,
        _context: &mut dyn ModifierNodeContext,
        _event: &PointerEvent,
    ) -> bool {
        false
    }

    fn hit_test(&self, _x: f32, _y: f32) -> bool {
        true
    }

    fn pointer_input_handler(&self) -> Option<Rc<dyn Fn(PointerEvent)>> {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PointerIconElement {
    icon: PointerIcon,
}

impl PointerIconElement {
    pub(crate) fn new(icon: PointerIcon) -> Self {
        Self { icon }
    }
}

impl ModifierNodeElement for PointerIconElement {
    type Node = PointerIconNode;

    fn create(&self) -> Self::Node {
        PointerIconNode::new(self.icon.clone())
    }

    fn update(&self, node: &mut Self::Node) {
        node.icon = self.icon.clone();
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::POINTER_INPUT
    }
}

/// Node that applies alpha transparency to its content.
#[derive(Debug)]
pub struct AlphaNode {
    alpha: f32,
    state: NodeState,
}

impl AlphaNode {
    /// Creates a node that draws its content at opacity `alpha`, clamped to the range 0.0 to 1.0.
    pub fn new(alpha: f32) -> Self {
        Self {
            alpha: alpha.clamp(0.0, 1.0),
            state: NodeState::new(),
        }
    }
}

impl DelegatableNode for AlphaNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl_draw_modifier_node!(AlphaNode);

/// Element that creates and updates alpha nodes.
#[derive(Debug, Clone, PartialEq)]
pub struct AlphaElement {
    alpha: f32,
}

impl AlphaElement {
    /// Creates an element for a node that draws its content at opacity `alpha`, clamped to the
    /// range 0.0 to 1.0.
    pub fn new(alpha: f32) -> Self {
        Self {
            alpha: alpha.clamp(0.0, 1.0),
        }
    }
}

impl Hash for AlphaElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_f32_value(state, self.alpha);
    }
}

impl ModifierNodeElement for AlphaElement {
    type Node = AlphaNode;

    fn create(&self) -> Self::Node {
        AlphaNode::new(self.alpha)
    }

    fn update(&self, node: &mut Self::Node) {
        let new_alpha = self.alpha.clamp(0.0, 1.0);
        if (node.alpha - new_alpha).abs() > f32::EPSILON {
            node.alpha = new_alpha;
        }
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::DRAW
    }
}

pub trait WindowRectSink {
    fn set(&self, coordinates: cranpose_ui_graphics::WindowCoordinates);
}

impl WindowRectSink for Cell<cranpose_ui_graphics::Rect> {
    fn set(&self, coordinates: cranpose_ui_graphics::WindowCoordinates) {
        Self::set(self, coordinates.bounds());
    }
}

impl WindowRectSink for Cell<cranpose_ui_graphics::WindowCoordinates> {
    fn set(&self, coordinates: cranpose_ui_graphics::WindowCoordinates) {
        Self::set(self, coordinates);
    }
}

struct StateWindowRectSink(cranpose_core::MutableState<cranpose_ui_graphics::Rect>);

impl WindowRectSink for StateWindowRectSink {
    fn set(&self, coordinates: cranpose_ui_graphics::WindowCoordinates) {
        self.0.set(coordinates.bounds());
    }
}

pub(crate) struct WindowRectReporterNode {
    sink: Rc<dyn WindowRectSink>,
    state: NodeState,
    _window_sink_lease: WindowGeometrySinkLease,
}

impl WindowRectReporterNode {
    pub(crate) fn new(sink: Rc<dyn WindowRectSink>) -> Self {
        Self {
            sink,
            state: NodeState::new(),
            _window_sink_lease: WindowGeometrySinkLease::acquire(),
        }
    }

    pub(crate) fn window_rect_sink(&self) -> Rc<dyn WindowRectSink> {
        Rc::clone(&self.sink)
    }
}

impl DelegatableNode for WindowRectReporterNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl_layout_modifier_node!(WindowRectReporterNode);

impl LayoutModifierNode for WindowRectReporterNode {
    fn measure(
        &self,
        _context: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui_layout::LayoutModifierMeasureResult {
        measure_pass_through(measurable, constraints, |_| (0.0, 0.0))
    }
}

#[derive(Clone)]
pub(crate) struct WindowRectReporterElement {
    sink: Rc<dyn WindowRectSink>,
}

impl WindowRectReporterElement {
    pub(crate) fn new(sink: Rc<Cell<cranpose_ui_graphics::Rect>>) -> Self {
        Self { sink }
    }

    pub(crate) fn from_coordinates(
        sink: Rc<Cell<cranpose_ui_graphics::WindowCoordinates>>,
    ) -> Self {
        Self { sink }
    }

    pub(crate) fn from_state(
        sink: cranpose_core::MutableState<cranpose_ui_graphics::Rect>,
    ) -> Self {
        Self {
            sink: Rc::new(StateWindowRectSink(sink)),
        }
    }
}

impl std::fmt::Debug for WindowRectReporterElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowRectReporterElement").finish()
    }
}

impl PartialEq for WindowRectReporterElement {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.sink, &other.sink)
    }
}

impl Eq for WindowRectReporterElement {}

impl Hash for WindowRectReporterElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::ptr::hash(Rc::as_ptr(&self.sink).cast::<()>(), state);
    }
}

impl_sink_reporter_element!(WindowRectReporterElement, WindowRectReporterNode);

pub(crate) struct SelectableTextNode {
    sink: Rc<crate::selection_container::SelectableGeometry>,
    state: NodeState,
    _window_sink_lease: WindowGeometrySinkLease,
}

impl SelectableTextNode {
    pub(crate) fn new(sink: Rc<crate::selection_container::SelectableGeometry>) -> Self {
        Self {
            sink,
            state: NodeState::new(),
            _window_sink_lease: WindowGeometrySinkLease::acquire(),
        }
    }

    pub(crate) fn geometry(&self) -> &crate::selection_container::SelectableGeometry {
        &self.sink
    }
}

impl DelegatableNode for SelectableTextNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl_layout_modifier_node!(SelectableTextNode);

impl LayoutModifierNode for SelectableTextNode {
    fn measure(
        &self,
        _context: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui_layout::LayoutModifierMeasureResult {
        measure_pass_through(measurable, constraints, |_| (0.0, 0.0))
    }
}

#[derive(Clone)]
pub(crate) struct SelectableTextElement {
    sink: Rc<crate::selection_container::SelectableGeometry>,
}

impl SelectableTextElement {
    pub(crate) fn new(sink: Rc<crate::selection_container::SelectableGeometry>) -> Self {
        Self { sink }
    }
}

impl std::fmt::Debug for SelectableTextElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectableTextElement").finish()
    }
}

impl PartialEq for SelectableTextElement {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.sink, &other.sink)
    }
}

impl Eq for SelectableTextElement {}

impl Hash for SelectableTextElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::ptr::hash(Rc::as_ptr(&self.sink), state);
    }
}

impl_sink_reporter_element!(SelectableTextElement, SelectableTextNode);

pub(crate) trait SizeSink {
    fn set(&self, size: Size);
}

impl SizeSink for Cell<Size> {
    fn set(&self, size: Size) {
        Self::set(self, size);
    }
}

struct StateSizeSink(cranpose_core::MutableState<Size>);

impl SizeSink for StateSizeSink {
    fn set(&self, size: Size) {
        self.0.set(size);
    }
}

pub(crate) struct SizeReporterNode {
    sink: Rc<dyn SizeSink>,
    state: NodeState,
    #[cfg(debug_assertions)]
    oscillation: Cell<(Size, Size, u32)>,
}

impl SizeReporterNode {
    pub(crate) fn new(sink: Rc<dyn SizeSink>) -> Self {
        Self {
            sink,
            state: NodeState::new(),
            #[cfg(debug_assertions)]
            oscillation: Cell::new((Size::default(), Size::default(), 0)),
        }
    }

    #[cfg(debug_assertions)]
    fn check_oscillation(&self, size: Size) {
        const ALTERNATION_CEILING: u32 = 64;
        let (last, second_last, count) = self.oscillation.get();
        let count = if size == second_last && size != last {
            count + 1
        } else if size == last {
            count
        } else {
            0
        };
        assert!(
            count <= ALTERNATION_CEILING,
            "size-reactive feedback loop: this node's measured size has \
             alternated between {last:?} and {size:?} for {count} passes — \
             its content's size depends on the size it reports (the \
             onSizeChanged self-reference hazard). Break the cycle by making \
             the reported size feed only content that does not change this \
             node's own measured size."
        );
        self.oscillation.set((size, last, count));
    }
}

impl DelegatableNode for SizeReporterNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl_layout_modifier_node!(SizeReporterNode);

impl LayoutModifierNode for SizeReporterNode {
    fn measure(
        &self,
        _context: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui_layout::LayoutModifierMeasureResult {
        measure_pass_through(measurable, constraints, |size| {
            #[cfg(debug_assertions)]
            self.check_oscillation(size);
            self.sink.set(size);
            (0.0, 0.0)
        })
    }
}

#[derive(Clone)]
pub(crate) struct SizeReporterElement {
    sink: Rc<dyn SizeSink>,
}

impl SizeReporterElement {
    pub(crate) fn new(sink: Rc<Cell<Size>>) -> Self {
        Self { sink }
    }

    pub(crate) fn from_state(sink: cranpose_core::MutableState<Size>) -> Self {
        Self {
            sink: Rc::new(StateSizeSink(sink)),
        }
    }
}

impl std::fmt::Debug for SizeReporterElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SizeReporterElement").finish()
    }
}

impl PartialEq for SizeReporterElement {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::addr_eq(Rc::as_ptr(&self.sink), Rc::as_ptr(&other.sink))
    }
}

impl Hash for SizeReporterElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (Rc::as_ptr(&self.sink) as *const () as usize).hash(state);
    }
}

impl_sink_reporter_element!(SizeReporterElement, SizeReporterNode);

#[cfg(test)]
#[path = "tests/modifier_nodes_tests.rs"]
mod tests;
