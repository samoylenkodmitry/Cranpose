use std::{borrow::Cow, cell::Ref, fmt, mem::size_of, ops::Deref, rc::Rc};

use cranpose_foundation::{PointerEvent, PointerEventKind};
use cranpose_ui_graphics::{
    ColorFilter, GraphicsLayer, LayerShape, PointerIcon, Rect, RenderEffect, RoundedCornerShape,
    Size,
};

mod drawn_text;
mod outer_layer;
mod primary;
mod snapshot;

pub use drawn_text::DrawnText;
use outer_layer::OuterLayer;
pub use outer_layer::OuterLayerSlice;
pub(crate) use primary::MultiSlice;
use primary::{PrimarySlice, TextSlice, TextSliceRef};
pub use snapshot::{ModifierSlicesRef, collect_modifier_slices, collect_slices_from_modifier};
pub(crate) use snapshot::{
    SlicesSnapshot, SlicesSource, SlicesStorage, TextFieldSliceCollector, collect_slices_aside,
    collect_text_field_slice,
};

use super::{ModifierChainHandle, Point, coordinator_rect::CoordinatorRect};
use crate::{
    draw::DrawCommand,
    text::{TextLayoutOptions, TextStyle},
    text_field_pan::TextPanResolver,
    text_field_presentation::TextFieldLayoutHandle,
};

#[derive(Clone, Default)]
pub(super) struct ExtraSlices {
    layer: Option<LayerSlices>,
    rare: RareSlices,
}

impl ExtraSlices {
    pub(super) fn is_empty(&self) -> bool {
        self.layer.is_none() && self.rare.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.layer = None;
        self.rare.clear();
    }
}

/// Snapshot of modifier node slices that impact draw and pointer subsystems.
#[derive(Clone, Default)]
pub struct ModifierNodeSlices {
    primary: PrimarySlice,
}

const _: () = assert!(
    size_of::<ModifierNodeSlices>() <= 24,
    "ModifierNodeSlices stays at most 24 B"
);

// What a chain's clips and graphics layers give: made at the chain's
// outermost clip or layer.
#[derive(Clone)]
struct LayerSlices {
    // How many leading draw commands come from modifiers chained before the
    // outermost clip or layer.
    draw_boundary: usize,
    clip_to_bounds: bool,
    // Where the outermost clip or layer sits: its coordinator, which a later
    // offset moves the content inside of.
    coordinator: Option<CoordinatorRect>,
    // Boxed again: a clip without a layer is common, and a layer takes 240
    // bytes.
    graphics_layer: Option<Box<GraphicsLayer>>,
    // The chain's last corner shape, which rounds the clip.
    corner_shape: Option<RoundedCornerShape>,
}

fn publish_pointer_input_size(rare: &RareSlices, size: Size) {
    for sink in &rare.pointer_input_sizes {
        sink.set(size);
    }
}

/// What few nodes' chains contribute: pointer input, window geometry sinks,
/// translated content and live layer resolvers.
#[derive(Clone, Default)]
struct RareSlices {
    pointer_inputs: Vec<Rc<dyn Fn(PointerEvent)>>,
    pointer_input_sizes: Vec<Rc<std::cell::Cell<Size>>>,
    pointer_icon: Option<PointerIcon>,
    motion_context_animated: bool,
    scrollable_container: bool,
    translated_content_context: bool,
    translated_content_context_identity: Option<usize>,
    translated_content_offset_reader: Option<Rc<dyn Fn() -> Point>>,
    text_window: Option<Rc<std::cell::Cell<cranpose_ui_graphics::WindowCoordinates>>>,
    viewport_window_rect: Option<Rc<dyn crate::modifier_nodes::WindowRectSink>>,
    graphics_layer_resolver: Option<Rc<dyn Fn() -> GraphicsLayer>>,
    placement_offset_resolver: Option<Rc<dyn Fn() -> Point>>,
    follows_window: bool,
    outer_layers: Vec<OuterLayer>,
    chain_guard: Option<Rc<ChainGuard>>,
    z_index: f32,
}

impl RareSlices {
    fn is_empty(&self) -> bool {
        self.pointer_inputs.is_empty()
            && self.pointer_input_sizes.is_empty()
            && self.pointer_icon.is_none()
            && !self.motion_context_animated
            && !self.scrollable_container
            && !self.translated_content_context
            && self.translated_content_context_identity.is_none()
            && self.translated_content_offset_reader.is_none()
            && self.text_window.is_none()
            && self.viewport_window_rect.is_none()
            && self.graphics_layer_resolver.is_none()
            && self.placement_offset_resolver.is_none()
            && !self.follows_window
            && self.outer_layers.is_empty()
            && self.chain_guard.is_none()
            && self.z_index == 0.0
    }

    fn clear(&mut self) {
        self.pointer_inputs.clear();
        self.pointer_input_sizes.clear();
        self.pointer_icon = None;
        self.motion_context_animated = false;
        self.scrollable_container = false;
        self.translated_content_context = false;
        self.translated_content_context_identity = None;
        self.translated_content_offset_reader = None;
        self.text_window = None;
        self.viewport_window_rect = None;
        self.graphics_layer_resolver = None;
        self.placement_offset_resolver = None;
        self.follows_window = false;
        self.outer_layers.clear();
        self.chain_guard = None;
        self.z_index = 0.0;
    }
}

struct ChainGuard {
    _handle: ModifierChainHandle,
}

/// The text, or a part of it, that a node's slices lend: a `Text`'s is
/// borrowed from its layout, which an update changes in place; a text
/// field's is held by the slices.
pub struct SliceTextRef<'a, T: ?Sized>(TextBorrow<'a, T>);

enum TextBorrow<'a, T: ?Sized> {
    Layout(Ref<'a, T>),
    Field(&'a T),
    Owned(Box<T>),
}

impl<T: ?Sized> Deref for SliceTextRef<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        match &self.0 {
            TextBorrow::Layout(text) => text,
            TextBorrow::Field(text) => text,
            TextBorrow::Owned(text) => text,
        }
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for SliceTextRef<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl<T: ?Sized + fmt::Display> fmt::Display for SliceTextRef<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl PartialEq<str> for SliceTextRef<'_, str> {
    fn eq(&self, other: &str) -> bool {
        **self == *other
    }
}

impl PartialEq<&str> for SliceTextRef<'_, str> {
    fn eq(&self, other: &&str) -> bool {
        **self == **other
    }
}

struct FieldText {
    content: crate::text::AnnotatedString,
    style: TextStyle,
    layout: TextFieldLayoutHandle,
    pan: TextPanResolver,
    coordinator: CoordinatorRect,
}

/// Counts and capacities of the data that modifier node slices hold, for memory diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModifierNodeSlicesDebugStats {
    /// Number of draw commands.
    pub draw_command_count: usize,
    /// Allocated capacity of the draw command list, in commands.
    pub draw_command_capacity: usize,
    /// Number of pointer input handlers.
    pub pointer_input_count: usize,
    /// Allocated capacity of the pointer input handler list, in handlers.
    pub pointer_input_capacity: usize,
    /// Whether the node shows text.
    pub has_text_content: bool,
    /// Whether the node carries a text style.
    pub has_text_style: bool,
    /// Whether the node carries text layout options.
    pub has_text_layout_options: bool,
    /// Whether the node carries a prepared text layout.
    pub has_prepared_text_layout: bool,
    /// Whether the node carries a graphics layer.
    pub has_graphics_layer: bool,
    /// Whether the graphics layer is read through a resolver that runs when the layer is used.
    pub has_graphics_layer_resolver: bool,
    /// Heap bytes of the draw command and pointer input handler lists, counted by capacity.
    pub heap_bytes: usize,
}

fn merge_graphics_layers(base: GraphicsLayer, overlay: GraphicsLayer) -> GraphicsLayer {
    GraphicsLayer {
        alpha: (base.alpha * overlay.alpha).clamp(0.0, 1.0),
        scale: base.scale * overlay.scale,
        scale_x: base.scale_x * overlay.scale_x,
        scale_y: base.scale_y * overlay.scale_y,
        rotation_x: base.rotation_x + overlay.rotation_x,
        rotation_y: base.rotation_y + overlay.rotation_y,
        rotation_z: base.rotation_z + overlay.rotation_z,
        camera_distance: transform_frame(&base, &overlay).camera_distance,
        transform_origin: transform_frame(&base, &overlay).transform_origin,
        translation_x: base.translation_x + overlay.translation_x,
        translation_y: base.translation_y + overlay.translation_y,
        shadow_elevation: overlay.shadow_elevation,
        ambient_shadow_color: overlay.ambient_shadow_color,
        spot_shadow_color: overlay.spot_shadow_color,
        shape: merged_layer_shape(&base, &overlay),
        clip: base.clip || overlay.clip,
        compositing_strategy: overlay.compositing_strategy,
        blend_mode: overlay.blend_mode,
        color_filter: compose_color_filters(base.color_filter, overlay.color_filter),
        render_effect: compose_render_effects(base.render_effect, overlay.render_effect),
        backdrop_effect: overlay.backdrop_effect.or(base.backdrop_effect),
        space: overlay.space.or(base.space),
    }
}

/// Which of two stacked layers merged into one frames the merged transform:
/// the later layer when it rotates or scales itself, else the earlier one. A
/// layer that neither rotates nor scales, such as a glass surface under a
/// tilt, leaves its camera and pivot at their defaults, and those would
/// replace the tilt's own.
fn transform_frame<'a>(base: &'a GraphicsLayer, overlay: &'a GraphicsLayer) -> &'a GraphicsLayer {
    let transforms = |layer: &GraphicsLayer| {
        layer.rotation_x != 0.0
            || layer.rotation_y != 0.0
            || layer.rotation_z != 0.0
            || layer.scale != 1.0
            || layer.scale_x != 1.0
            || layer.scale_y != 1.0
    };
    if transforms(overlay) || !transforms(base) {
        overlay
    } else {
        base
    }
}

/// The shape of two stacked layers merged into one: the layer that clips
/// owns it, else the layer that carries the backdrop (its effect covers that
/// shape), else the later layer, whose default resets it like every other
/// parent-local field.
fn merged_layer_shape(base: &GraphicsLayer, overlay: &GraphicsLayer) -> LayerShape {
    if overlay.clip || (!base.clip && overlay.backdrop_effect.is_some()) {
        overlay.shape
    } else if base.clip || base.backdrop_effect.is_some() {
        base.shape
    } else {
        overlay.shape
    }
}

fn compose_render_effects(
    outer: Option<RenderEffect>,
    inner: Option<RenderEffect>,
) -> Option<RenderEffect> {
    match (outer, inner) {
        (None, None) => None,
        (Some(effect), None) | (None, Some(effect)) => Some(effect),
        (Some(outer_effect), Some(inner_effect)) => Some(inner_effect.then(outer_effect)),
    }
}

fn compose_color_filters(
    base: Option<ColorFilter>,
    overlay: Option<ColorFilter>,
) -> Option<ColorFilter> {
    match (base, overlay) {
        (None, None) => None,
        (Some(filter), None) | (None, Some(filter)) => Some(filter),
        (Some(filter), Some(next)) => Some(filter.compose(&next)),
    }
}

impl ModifierNodeSlices {
    /// Returns the node's draw commands in the order they draw.
    #[inline]
    pub fn draw_commands(&self) -> &[DrawCommand] {
        self.primary.draw_commands()
    }

    /// How many leading [`draw_commands`](Self::draw_commands) come from
    /// modifiers chained before the node's innermost graphics layer or clip.
    /// Those draw outside that layer, either in a plain wrapper before every
    /// layer or inside one of [`outer_layers`](Self::outer_layers).
    #[inline]
    pub fn outer_draw_command_count(&self) -> usize {
        self.layer().map_or(0, |layer| layer.draw_boundary)
    }

    /// How many clip or graphics layers precede the node's innermost layer.
    #[inline]
    pub fn outer_layer_count(&self) -> usize {
        self.rare().map_or(0, |rare| rare.outer_layers.len())
    }

    /// Returns the `index`-th outer clip or graphics layer, from outermost to
    /// innermost.
    #[inline]
    pub fn outer_layer(&self, index: usize) -> Option<OuterLayerSlice<'_>> {
        self.rare()?
            .outer_layers
            .get(index)
            .map(OuterLayerSlice::new)
    }

    /// Outer clip or graphics layers chained before the node's innermost layer,
    /// from outermost to innermost.
    #[inline]
    pub fn outer_layers(&self) -> impl ExactSizeIterator<Item = OuterLayerSlice<'_>> + '_ {
        self.rare()
            .map_or(&[][..], |rare| rare.outer_layers.as_slice())
            .iter()
            .map(OuterLayerSlice::new)
    }

    /// Returns whether the node needs at least one wrapper around its
    /// innermost layer, either for leading draw commands or for outer layers.
    #[inline]
    pub fn has_outer_wrapper(&self) -> bool {
        self.outer_layer_count() > 0 || self.outer_draw_command_count() > 0
    }

    /// Extends `parent`'s layout-to-window transform with every outer graphics
    /// layer chained before the node's innermost layer, for a node at `origin`
    /// of `node_size`.
    pub fn outer_transform_to_window(
        &self,
        mut parent: Option<cranpose_ui_graphics::ProjectiveTransform>,
        origin: Point,
        node_size: Size,
    ) -> Option<cranpose_ui_graphics::ProjectiveTransform> {
        if let Some(rare) = self.rare() {
            for outer in &rare.outer_layers {
                let slice = OuterLayerSlice::new(outer);
                if let Some(layer) = slice.graphics_layer() {
                    parent = cranpose_ui_graphics::layer_transform::laid_out_transform_to_window(
                        parent,
                        origin,
                        slice.layer_bounds(node_size),
                        &layer,
                    );
                }
            }
        }
        parent
    }

    /// Extends `parent`'s layout-to-window transform with every graphics layer
    /// in this chain, from outermost to innermost, for a node at `origin` of
    /// `node_size`.
    pub fn transform_to_window(
        &self,
        parent: Option<cranpose_ui_graphics::ProjectiveTransform>,
        origin: Point,
        node_size: Size,
    ) -> Option<cranpose_ui_graphics::ProjectiveTransform> {
        let outer = self.outer_transform_to_window(parent, origin, node_size);
        self.graphics_layer().map_or(outer, |layer| {
            cranpose_ui_graphics::layer_transform::laid_out_transform_to_window(
                outer,
                origin,
                self.layer_bounds(node_size),
                &layer,
            )
        })
    }

    #[inline]
    fn layer(&self) -> Option<&LayerSlices> {
        self.primary.extra().and_then(|extra| extra.layer.as_ref())
    }

    fn layer_depth(&self) -> usize {
        if self.layer().is_some() {
            self.outer_layer_count() + 1
        } else {
            0
        }
    }

    fn split_layer(&mut self) {
        let Some(extra) = self.primary.extra_if_present_mut() else {
            return;
        };
        let Some(current) = extra.layer.take() else {
            return;
        };
        let resolver = extra.rare.graphics_layer_resolver.take();
        extra.rare.outer_layers.push(OuterLayer {
            draw_boundary: current.draw_boundary,
            clip_to_bounds: current.clip_to_bounds,
            coordinator: current.coordinator,
            graphics_layer: current.graphics_layer,
            graphics_layer_resolver: resolver,
            corner_shape: current.corner_shape,
        });
    }

    fn insert_background_draw(
        &mut self,
        insert_index: usize,
        layer_depth: usize,
        command: DrawCommand,
    ) {
        self.primary.insert_draw(insert_index, command);
        let Some(extra) = self.primary.extra_if_present_mut() else {
            return;
        };
        let outer_count = extra.rare.outer_layers.len();
        for outer in &mut extra.rare.outer_layers[layer_depth.min(outer_count)..] {
            outer.draw_boundary += 1;
        }
        if layer_depth <= outer_count
            && let Some(layer) = extra.layer.as_mut()
        {
            layer.draw_boundary += 1;
        }
    }

    // The layer part, made at the chain's outermost clip or layer, which
    // the draw commands so far precede.
    fn layer_mut(&mut self) -> &mut LayerSlices {
        let draw_boundary = self.primary.draw_len();
        let extra = self.primary.extra_mut();
        extra.layer.get_or_insert_with(|| LayerSlices {
            draw_boundary,
            clip_to_bounds: false,
            coordinator: None,
            graphics_layer: None,
            corner_shape: None,
        })
    }

    // The boxed rare fields when the chain set any; see `RareSlices`.
    #[inline]
    fn rare(&self) -> Option<&RareSlices> {
        self.primary.extra().map(|extra| &extra.rare)
    }

    fn rare_mut(&mut self) -> &mut RareSlices {
        &mut self.primary.extra_mut().rare
    }

    /// Returns the node's pointer input handlers in chain order.
    #[inline]
    pub fn pointer_inputs(&self) -> &[Rc<dyn Fn(PointerEvent)>] {
        self.rare().map_or(&[], |rare| &rare.pointer_inputs)
    }

    /// Dispatches an event whose position is already local to this layout node.
    /// Consumed events stop propagation except for release and cancellation,
    /// which reach every handler so each can finish its active interaction.
    pub fn dispatch_pointer_event(&self, event: PointerEvent) {
        let deliver_consumed =
            matches!(event.kind, PointerEventKind::Up | PointerEventKind::Cancel)
                || (event.kind == PointerEventKind::Move
                    && event.buttons != cranpose_foundation::PointerButtons::NONE);
        for handler in self.pointer_inputs() {
            if event.is_consumed() && !deliver_consumed {
                break;
            }
            handler(event.clone());
        }
    }

    /// The write targets for this node's resolved size, one per pointer-input
    /// node that exposes a size to its handler. See
    /// [`ModifierNodeSlices::publish_pointer_input_size`].
    pub fn pointer_input_size_sinks(&self) -> &[Rc<std::cell::Cell<Size>>] {
        self.rare().map_or(&[], |rare| &rare.pointer_input_sizes)
    }

    /// Publishes this layout node's resolved size to every pointer-input
    /// handler attached to it, so `PointerInputScope::size()` reports the
    /// node's real dimensions.
    ///
    /// Called by every pass that resolves a node's geometry (the layout `place`
    /// passes and the per-frame scene build), so the size is current before any
    /// pointer event for that frame is dispatched and tracks resizes.
    ///
    /// `size` is the node's layout box — the same box the dispatched
    /// [`PointerEvent`] positions are made local to — so handlers can compare
    /// event coordinates against it directly.
    pub fn publish_pointer_input_size(&self, size: Size) {
        if let Some(rare) = self.rare() {
            publish_pointer_input_size(rare, size);
        }
    }

    /// Where the node draws among its siblings: the sum of its `z_index`
    /// modifiers.
    #[inline]
    pub fn z_index(&self) -> f32 {
        self.rare().map_or(0.0, |rare| rare.z_index)
    }

    /// The pointer's appearance over this node, when a `pointer_icon`
    /// modifier names one. The innermost declaration in the chain wins.
    #[inline]
    pub fn pointer_icon(&self) -> Option<&PointerIcon> {
        self.rare()?.pointer_icon.as_ref()
    }

    /// Returns whether the node clips its content to its bounds.
    #[inline]
    pub fn clip_to_bounds(&self) -> bool {
        self.layer().is_some_and(|layer| layer.clip_to_bounds)
    }

    /// The bounds of the node's layer in a node of `node_size`, where its
    /// clip cuts and its transforms pivot: as in Compose, the rect of the
    /// coordinator its outermost clip or graphics layer wraps, so an offset
    /// declared after it moves the content inside the layer rather than the
    /// layer. The node's own rect when it has neither.
    #[inline]
    pub fn layer_bounds(&self, node_size: Size) -> Rect {
        self.layer()
            .and_then(|layer| layer.coordinator.as_ref())
            .map_or_else(|| Rect::from_size(node_size), |layer| layer.rect(node_size))
    }

    /// Publishes geometry in window coordinates through the same transform as
    /// rendering; none without a `transform`, inside a mesh surface whose
    /// scene publishes it. `clip` is the window rect the node's ancestors
    /// leave visible, `None` when none of them clips. Pointer-input sizes
    /// stay in the node's local coordinates.
    #[doc(hidden)]
    pub fn publish_window_geometry(
        &self,
        origin: Point,
        transform: Option<cranpose_ui_graphics::ProjectiveTransform>,
        clip: Option<Rect>,
        size: Size,
    ) {
        // Every sink is a rare slice: most nodes have none to publish to.
        let Some(rare) = self.rare() else {
            return;
        };
        if let Some(transform) = transform
            && (rare.text_window.is_some() || rare.viewport_window_rect.is_some())
        {
            let window = cranpose_ui_graphics::WindowCoordinates {
                size,
                local_to_window: cranpose_ui_graphics::ProjectiveTransform::translation(
                    origin.x, origin.y,
                )
                .then(transform),
                clip,
            };
            if let Some(sink) = &rare.text_window {
                sink.set(window);
            }
            if let Some(sink) = &rare.viewport_window_rect {
                sink.set(window);
            }
        }
        publish_pointer_input_size(rare, size);
    }

    /// Returns whether a scroll container on this node is moving its content, for example in a
    /// fling or a settle.
    pub fn motion_context_animated(&self) -> bool {
        self.rare().is_some_and(|rare| rare.motion_context_animated)
    }

    /// Returns whether this node carries a scrollable container modifier.
    pub fn scrollable_container(&self) -> bool {
        self.rare().is_some_and(|rare| rare.scrollable_container)
    }

    /// Returns whether this node is a scroll container that draws its content translated by
    /// [`Self::translated_content_offset`].
    pub fn translated_content_context(&self) -> bool {
        self.rare()
            .is_some_and(|rare| rare.translated_content_context)
    }

    /// Returns an identifier of that scroll container that stays the same while it lives, or `None`
    /// when the node is not one.
    pub fn translated_content_context_identity(&self) -> Option<usize> {
        self.rare()?.translated_content_context_identity
    }

    /// Returns the offset in logical pixels by which the scroll container translates its content
    /// now, or `None` when the node has no such offset.
    pub fn translated_content_offset(&self) -> Option<Point> {
        self.rare()?
            .translated_content_offset_reader
            .as_ref()
            .map(|reader| reader())
    }

    /// Whether the node shows a `Text`'s or a text field's text.
    #[inline]
    pub fn has_text(&self) -> bool {
        self.primary.text().is_some()
    }

    /// Returns the plain text the node shows, or `None` when the node shows no text.
    pub fn text_content(&self) -> Option<SliceTextRef<'_, str>> {
        Some(SliceTextRef(match self.primary.text()? {
            TextSliceRef::Field(field) => TextBorrow::Field(field.content.text()),
            text => TextBorrow::Layout(text.text_layout()?.text_str()),
        }))
    }

    /// Returns the text the node shows with its span styles, or `None` when the node shows no text.
    pub fn annotated_text(&self) -> Option<SliceTextRef<'_, crate::text::AnnotatedString>> {
        Some(SliceTextRef(match self.primary.text()? {
            TextSliceRef::Field(field) => TextBorrow::Field(&field.content),
            text => TextBorrow::Owned(Box::new(text.text_layout()?.annotated_text())),
        }))
    }

    pub(crate) fn annotated_text_owned(&self) -> Option<crate::text::AnnotatedString> {
        Some(match self.primary.text()? {
            TextSliceRef::Field(field) => field.content.clone(),
            text => text.text_layout()?.annotated_text(),
        })
    }

    /// Where the text draws in a node of `node_size`: the rect its layout put
    /// the text in, after every layout modifier before it.
    #[inline]
    pub fn text_content_rect(&self, node_size: Size) -> Rect {
        self.primary.text().map_or(
            Rect {
                x: 0.0,
                y: 0.0,
                width: node_size.width,
                height: node_size.height,
            },
            |text| text.rect(node_size),
        )
    }

    /// Returns the style of the text the node shows, or `None` when the node shows no text.
    pub fn text_style(&self) -> Option<SliceTextRef<'_, TextStyle>> {
        Some(SliceTextRef(match self.primary.text()? {
            TextSliceRef::Field(field) => TextBorrow::Field(&field.style),
            text => TextBorrow::Layout(text.text_layout()?.style()),
        }))
    }

    /// Returns the layout options of the text the node shows, or `None` when the node shows no
    /// text. A text field reports the default options.
    #[inline]
    pub fn text_layout_options(&self) -> Option<TextLayoutOptions> {
        match self.primary.text()? {
            TextSliceRef::Field(_) => Some(TextLayoutOptions::default()),
            text => Some(text.text_layout()?.options()),
        }
    }

    /// Returns the resolver of how far a text field moves its text, or `None` when the node has
    /// no text field.
    ///
    /// The resolver takes the size of the content viewport and returns the scroll offset that
    /// keeps the cursor visible. Renderers subtract this offset from the text origin, so the
    /// glyphs move together with the cursor and the selection.
    #[inline]
    pub fn text_pan_resolver(&self) -> Option<TextPanResolver> {
        match self.primary.text()? {
            TextSliceRef::Field(field) => Some(Rc::clone(&field.pan)),
            _ => None,
        }
    }

    /// The write target for a text node's size and local-to-window
    /// transform, used by editable and selectable text for caret, selection
    /// and pointer geometry and a focused field's window bounds.
    pub fn text_window(
        &self,
    ) -> Option<&Rc<std::cell::Cell<cranpose_ui_graphics::WindowCoordinates>>> {
        self.rare()?.text_window.as_ref()
    }

    /// Whether a layer of this node reads where another node is in the window:
    /// the scene reads its layer again at the end of each update, after it
    /// published every window geometry.
    pub fn follows_window(&self) -> bool {
        self.rare().is_some_and(|rare| rare.follows_window)
    }

    /// The write target for a scroll container's composited window rect, if this
    /// node carries a `report_window_rect` modifier. The layout pass writes the
    /// node's true on-screen viewport rect here so a `BringIntoViewResponder`
    /// can scroll a focused field's caret above the soft keyboard.
    pub fn viewport_window_rect(&self) -> Option<&Rc<dyn crate::modifier_nodes::WindowRectSink>> {
        self.rare()?.viewport_window_rect.as_ref()
    }

    /// Returns the text layout this node's `Text` or text field produced when
    /// layout last measured it, laid out at the same width.
    ///
    /// A text field's layout is its current text wrapped at the width its
    /// caret and selection are placed on. `None` when the node carries no text,
    /// or carries a `Text` that has not been measured yet.
    #[inline]
    pub fn measured_text_layout(&self) -> Option<Rc<crate::text::PreparedTextLayout>> {
        match self.primary.text()? {
            TextSliceRef::Field(field) => Some(field.layout.measured_layout(&field.style)),
            text => text.text_layout()?.measured_layout(),
        }
    }

    /// The text the node draws in a node of `node_size`, as a renderer takes
    /// it: `None` when the node carries no text, or a `Text` that has not been
    /// measured yet.
    #[inline]
    pub fn drawn_text(&self, node_size: Size) -> Option<DrawnText> {
        let text = self.primary.text()?;
        let (layout, pan) = match text {
            TextSliceRef::Field(field) => (
                field.layout.measured_layout(&field.style),
                Some(Rc::clone(&field.pan)),
            ),
            text => (text.text_layout()?.measured_layout()?, None),
        };
        Some(DrawnText {
            rect: text.rect(node_size),
            pan,
            layout,
        })
    }

    /// Returns the graphics layer that the layer modifiers of the chain combine into, or `None`
    /// when the chain has none: lent when the chain holds it, built when a layer block computes
    /// it.
    #[inline]
    pub fn graphics_layer(&self) -> Option<Cow<'_, GraphicsLayer>> {
        if let Some(resolve) = self
            .rare()
            .and_then(|rare| rare.graphics_layer_resolver.as_ref())
        {
            Some(Cow::Owned(resolve()))
        } else {
            self.layer()
                .and_then(|layer| layer.graphics_layer.as_deref())
                .map(Cow::Borrowed)
        }
    }

    /// Whether the chain sets a graphics layer, live or fixed, without
    /// resolving a live one as [`Self::graphics_layer`] does.
    #[inline]
    pub fn has_graphics_layer(&self) -> bool {
        self.held_graphics_layer()
            || self
                .rare()
                .is_some_and(|rare| rare.graphics_layer_resolver.is_some())
    }

    /// Returns the combined placement offset from lazy offset modifiers (`Modifier::offset_with`,
    /// `Modifier::absolute_offset_with`) in the chain, in logical pixels.
    #[inline]
    pub fn placement_offset(&self) -> Point {
        self.rare()
            .and_then(|rare| rare.placement_offset_resolver.as_ref())
            .map_or_else(Point::default, |resolve| resolve())
    }

    pub(crate) fn has_live_graphics_layer(&self) -> bool {
        self.rare().is_some_and(|rare| {
            rare.graphics_layer_resolver.is_some()
                || rare
                    .outer_layers
                    .iter()
                    .any(|outer| outer.graphics_layer_resolver.is_some())
        })
    }

    fn push_placement_offset(&mut self, resolver: Rc<dyn Fn() -> Point>) {
        let existing = self
            .rare()
            .and_then(|rare| rare.placement_offset_resolver.clone());
        let combined: Rc<dyn Fn() -> Point> = match existing {
            None => resolver,
            Some(prev) => Rc::new(move || {
                let a = prev();
                let b = resolver();
                Point::new(a.x + b.x, a.y + b.y)
            }),
        };
        self.rare_mut().placement_offset_resolver = Some(combined);
    }

    /// The rounded corner shape the chain's clip to bounds cuts with: the
    /// chain's last corner shape. `None` when the chain does not clip to
    /// its bounds or sets no corner shape.
    pub fn clip_shape(&self) -> Option<RoundedCornerShape> {
        self.layer()
            .filter(|layer| layer.clip_to_bounds)
            .and_then(|layer| layer.corner_shape)
    }

    // Takes `shape`, the chain's last corner shape, for the clip of the
    // chain's layer; a chain with no clip or layer reads none.
    fn set_corner_shape(&mut self, shape: Option<RoundedCornerShape>) {
        if let Some(layer) = self
            .primary
            .extra_if_present_mut()
            .and_then(|extra| extra.layer.as_mut())
        {
            layer.corner_shape = shape;
        }
    }

    // Records the layer's coordinator when this is the first coordinator of
    // the active clip or graphics layer.
    fn enter_layer(&mut self, coordinator: impl FnOnce() -> CoordinatorRect) {
        let layer = self.layer_mut();
        if layer.coordinator.is_none() {
            layer.coordinator = Some(coordinator());
        }
    }

    // Moves the active layer's coordinator to `site`, used when a clip or
    // graphics layer merges onto an offset-only layer at a later coordinator.
    fn set_layer_coordinator(&mut self, coordinator: CoordinatorRect) {
        self.layer_mut().coordinator = Some(coordinator);
    }

    // Whether the chain holds a fixed graphics layer.
    fn held_graphics_layer(&self) -> bool {
        self.layer()
            .is_some_and(|layer| layer.graphics_layer.is_some())
    }

    fn push_graphics_layer(
        &mut self,
        layer: GraphicsLayer,
        resolver: Option<Rc<dyn Fn() -> GraphicsLayer>>,
    ) {
        let existing_snapshot = self
            .layer()
            .and_then(|layer| layer.graphics_layer.as_deref().cloned());
        let next_snapshot = existing_snapshot.as_ref().map_or_else(
            || layer.clone(),
            |current| merge_graphics_layers(current.clone(), layer.clone()),
        );
        let existing_resolver = self
            .rare()
            .and_then(|rare| rare.graphics_layer_resolver.clone());

        match &mut self.layer_mut().graphics_layer {
            Some(held) => **held = next_snapshot,
            held @ None => *held = Some(Box::new(next_snapshot)),
        }
        let merged_resolver: Option<Rc<dyn Fn() -> GraphicsLayer>> =
            match (existing_resolver, resolver) {
                (None, None) => None,
                (Some(current_resolver), None) => Some(Rc::new(move || {
                    merge_graphics_layers(current_resolver(), layer.clone())
                })),
                (None, Some(next_resolver)) => {
                    let base = existing_snapshot.unwrap_or_default();
                    Some(Rc::new(move || {
                        merge_graphics_layers(base.clone(), next_resolver())
                    }))
                }
                (Some(current_resolver), Some(next_resolver)) => Some(Rc::new(move || {
                    merge_graphics_layers(current_resolver(), next_resolver())
                })),
            };
        if merged_resolver.is_some() {
            self.rare_mut().graphics_layer_resolver = merged_resolver;
        }
    }

    /// Returns these slices holding `handle`, which keeps the node chain they come from alive.
    pub fn with_chain_guard(mut self, handle: ModifierChainHandle) -> Self {
        self.rare_mut().chain_guard = Some(Rc::new(ChainGuard { _handle: handle }));
        self
    }

    /// Returns counts and capacities of the slices' data, for memory diagnostics.
    pub fn debug_stats(&self) -> ModifierNodeSlicesDebugStats {
        let draw_command_bytes = self.primary.draw_heap_capacity() * size_of::<DrawCommand>();
        let pointer_input_capacity = self.rare().map_or(0, |rare| rare.pointer_inputs.capacity());
        let pointer_input_bytes = pointer_input_capacity * size_of::<Rc<dyn Fn(PointerEvent)>>();
        let has_text = self.primary.text().is_some();
        ModifierNodeSlicesDebugStats {
            draw_command_count: self.primary.draw_len(),
            draw_command_capacity: self.primary.draw_capacity(),
            pointer_input_count: self.pointer_inputs().len(),
            pointer_input_capacity,
            has_text_content: has_text,
            has_text_style: has_text,
            has_text_layout_options: has_text,
            has_prepared_text_layout: has_text,
            has_graphics_layer: self.held_graphics_layer(),
            has_graphics_layer_resolver: self
                .rare()
                .is_some_and(|rare| rare.graphics_layer_resolver.is_some()),
            heap_bytes: draw_command_bytes + pointer_input_bytes,
        }
    }

    // Whether the chain gave nothing: no draws, text, layer, clip, shape or
    // rare part.
    fn is_empty(&self) -> bool {
        self.primary.is_empty()
    }

    /// Resets the slice collection for reuse, retaining vector capacity.
    #[inline]
    pub fn clear(&mut self) {
        if !self.is_empty() {
            self.primary.clear();
        }
    }
}

impl fmt::Debug for ModifierNodeSlices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModifierNodeSlices")
            .field("draw_commands", &self.primary.draw_len())
            .field("pointer_inputs", &self.pointer_inputs().len())
            .field("pointer_icon", &self.pointer_icon())
            .field("clip_to_bounds", &self.clip_to_bounds())
            .field("motion_context_animated", &self.motion_context_animated())
            .field(
                "translated_content_context",
                &self.translated_content_context(),
            )
            .field(
                "translated_content_context_identity",
                &self.translated_content_context_identity(),
            )
            .field(
                "translated_content_offset",
                &self.translated_content_offset(),
            )
            .field("text_content", &self.annotated_text())
            .field("text_style", &self.text_style())
            .field("text_layout_options", &self.text_layout_options())
            .field(
                "graphics_layer",
                &self.layer().and_then(|layer| layer.graphics_layer.as_ref()),
            )
            .field(
                "graphics_layer_resolver",
                &self
                    .rare()
                    .is_some_and(|rare| rare.graphics_layer_resolver.is_some()),
            )
            .field("clip_shape", &self.clip_shape())
            .finish()
    }
}

#[cfg(test)]
#[path = "tests/slices_tests.rs"]
mod tests;
