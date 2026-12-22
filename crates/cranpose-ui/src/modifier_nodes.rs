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
use cranpose_ui_graphics::{DrawScope, PointerIcon};

mod alignment;
mod background;
pub(crate) mod clickable;
mod clip;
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
pub use fill::{FillDirection, FillElement};
pub(crate) use graphics_layer::{
    GraphicsLayerElement, GraphicsLayerNode, LazyGraphicsLayerElement,
};
pub(crate) use intrinsic_size::IntrinsicSizeElement;
pub use offset::{FractionalOffsetElement, OffsetElement};
pub use padding::PaddingElement;
pub(crate) use padding::device_padding;
pub use size::SizeElement;
pub(crate) use weight::WeightElement;

use crate::{
    draw::DrawCommand,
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
        crate::render_state::clear_draw_observations_for_node(node_id);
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

    /// The draw command stroking the border over the content.
    pub(crate) fn command(&self) -> DrawCommand {
        let Self {
            width,
            brush,
            shape,
        } = self.clone();
        DrawCommand::Overlay(Rc::new(move |scope| {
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
        }))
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
        DrawCommandNode::new(vec![self.command()])
    }

    fn update(&self, node: &mut Self::Node) {
        node.commands = vec![self.command()];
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

pub(crate) struct DrawCommandNode {
    commands: Vec<DrawCommand>,
    node_id: Cell<Option<NodeId>>,
    state: NodeState,
}

impl DrawCommandNode {
    pub(crate) fn new(commands: Vec<DrawCommand>) -> Self {
        Self {
            commands,
            node_id: Cell::new(None),
            state: NodeState::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn commands(&self) -> &[DrawCommand] {
        &self.commands
    }

    pub(crate) fn observed_commands(
        &self,
        modifier_index: usize,
    ) -> impl Iterator<Item = DrawCommand> + '_ {
        let node_id = self.node_id.get();
        self.commands
            .iter()
            .cloned()
            .enumerate()
            .map(move |(index, command)| {
                observe_draw_command(command, node_id, modifier_index, index)
            })
    }
}

impl DelegatableNode for DrawCommandNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for DrawCommandNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        attach_draw_observer(&self.node_id, context);
    }

    fn on_detach(&mut self) {
        detach_draw_observer(&self.node_id);
    }

    fn as_draw_node(&self) -> Option<&dyn DrawModifierNode> {
        Some(self)
    }

    fn as_draw_node_mut(&mut self) -> Option<&mut dyn DrawModifierNode> {
        Some(self)
    }
}

impl DrawModifierNode for DrawCommandNode {}

fn observe_draw_command(
    command: DrawCommand,
    node_id: Option<NodeId>,
    modifier_index: usize,
    command_index: usize,
) -> DrawCommand {
    let Some(node_id) = node_id else {
        return command;
    };
    let observation =
        crate::render_state::DrawObservationScope::new(node_id, modifier_index, command_index);
    let wrap = |draw: crate::draw::DrawCommandFn| -> crate::draw::DrawCommandFn {
        Rc::new(move |scope| {
            crate::render_state::observe_draw_reads(observation, || draw(scope));
        })
    };
    match command {
        DrawCommand::Behind(draw) => DrawCommand::Behind(wrap(draw)),
        DrawCommand::WithContent(draw) => DrawCommand::WithContent(wrap(draw)),
        DrawCommand::Overlay(draw) => DrawCommand::Overlay(wrap(draw)),
        // A background reads no state.
        background @ DrawCommand::Background(_) => background,
    }
}

fn draw_command_closure_identity(cmd: &DrawCommand) -> Option<*const ()> {
    match cmd {
        DrawCommand::Behind(f) | DrawCommand::WithContent(f) | DrawCommand::Overlay(f) => {
            Some(Rc::as_ptr(f) as *const ())
        }
        DrawCommand::Background(_) => None,
    }
}

#[derive(Clone)]
pub(crate) struct DrawCommandElement {
    commands: Vec<DrawCommand>,
}

impl DrawCommandElement {
    pub(crate) fn new(command: DrawCommand) -> Self {
        Self {
            commands: vec![command],
        }
    }

    pub(crate) fn from_commands(commands: Vec<DrawCommand>) -> Self {
        Self { commands }
    }
}

impl std::fmt::Debug for DrawCommandElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrawCommandElement")
            .field("commands", &self.commands.len())
            .finish()
    }
}

impl PartialEq for DrawCommandElement {
    fn eq(&self, other: &Self) -> bool {
        if self.commands.len() != other.commands.len() {
            return false;
        }
        self.commands
            .iter()
            .zip(other.commands.iter())
            .all(|(a, b)| a.same_as(b))
    }
}

impl Eq for DrawCommandElement {}

impl Hash for DrawCommandElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "draw_commands".hash(state);
        self.commands.len().hash(state);
        for command in &self.commands {
            std::mem::discriminant(command).hash(state);
            draw_command_closure_identity(command).hash(state);
        }
    }
}

impl ModifierNodeElement for DrawCommandElement {
    type Node = DrawCommandNode;

    fn create(&self) -> Self::Node {
        DrawCommandNode::new(self.commands.clone())
    }

    fn update(&self, node: &mut Self::Node) {
        node.commands.clone_from(&self.commands);
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::DRAW
    }
}

#[cfg(test)]
#[path = "tests/modifier_nodes_tests.rs"]
mod tests;
