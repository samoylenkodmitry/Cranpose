//! Collecting a chain's slices: the snapshot a node shares with the render
//! graph, and the walk over the chain that fills it.

use std::{
    any::{Any, TypeId},
    cell::Cell,
    ops::Deref,
    rc::Rc,
};

use cranpose_foundation::{ModifierNode, ModifierNodeChain, NodeCapabilities};
use cranpose_ui_graphics::{EdgeInsets, RoundedCornerShape};
use smallvec::SmallVec;

use super::{
    super::{ModifierChainHandle, coordinator_rect::CoordinatorRect},
    FieldText, ModifierNodeSlices, TextSlice,
};
use crate::{
    draw::DrawCommand,
    modifier::{
        Modifier,
        offset::{OffsetPxNode, OffsetReads},
        scroll::{MotionContextAnimatedNode, TranslatedContentContextNode},
    },
    modifier_nodes::{
        BackgroundElement, ClickableNode, ClipToBoundsElement, CornerShapeElement, DrawCommandNode,
        GraphicsLayerNode, PaddingElement, PointerIconNode, SelectableTextNode,
        WindowRectReporterNode, clickable::ClickLook,
    },
    text_field_modifier_node::TextFieldModifierNode,
    text_modifier_node::TextModifierNode,
    widgets::nodes::LayoutParts,
};

/// Records `node`'s pointer icon when it declares one, leaving the icon already
/// collected in place when it does not.
///
/// The chain is walked head to tail, so the innermost declaration is the last
/// one written and the one that survives.
fn collect_pointer_icon(node: &dyn Any, slices: &mut ModifierNodeSlices) {
    if let Some(icon_node) = node.downcast_ref::<PointerIconNode>() {
        slices.rare_mut().pointer_icon = Some(icon_node.icon().clone());
    }
}

/// Collects modifier node slices directly from a reconciled [`ModifierNodeChain`]
/// that no layout places: its draws sit inside the padding before them.
pub fn collect_modifier_slices(chain: &ModifierNodeChain) -> ModifierNodeSlices {
    let mut slices = ModifierNodeSlices::default();
    collect_modifier_slices_into(chain, &mut slices, None, 1.0);
    slices
}

pub(crate) enum SlicesStorage {
    Inline(ModifierNodeSlices),
    Shared(Rc<ModifierNodeSlices>),
}

const _: () = assert!(
    size_of::<SlicesStorage>() <= 24,
    "SlicesStorage stays at most 24 B"
);

impl Default for SlicesStorage {
    fn default() -> Self {
        Self::Inline(ModifierNodeSlices::default())
    }
}

impl SlicesStorage {
    #[inline]
    fn as_slices(&self) -> &ModifierNodeSlices {
        match self {
            Self::Inline(slices) => slices,
            Self::Shared(slices) => slices,
        }
    }

    #[inline]
    pub(crate) fn borrow(&self) -> ModifierSlicesRef<'_> {
        ModifierSlicesRef(SlicesRead::Held(self))
    }

    #[inline]
    pub(crate) fn get(&mut self) -> Rc<ModifierNodeSlices> {
        if let Self::Shared(shared) = self {
            return Rc::clone(shared);
        }
        self.promote_shared()
    }

    #[cold]
    #[inline(never)]
    fn promote_shared(&mut self) -> Rc<ModifierNodeSlices> {
        match self {
            Self::Shared(shared) => Rc::clone(shared),
            Self::Inline(slices) => {
                if slices.is_empty() {
                    return crate::thread_state::with(|state| {
                        Rc::clone(state.empty_slices.get_or_init(Rc::default))
                    });
                }
                let shared = Rc::new(std::mem::take(slices));
                let out = Rc::clone(&shared);
                *self = Self::Shared(shared);
                out
            }
        }
    }

    pub(crate) fn collect(&mut self, source: &SlicesSource<'_>) {
        let SlicesSource {
            chain,
            parts,
            density,
        } = *source;
        let parts = Some(parts);
        let caps = chain.capabilities();
        if !chain_has_slice_work(chain) {
            match self {
                Self::Inline(slices) => slices.clear(),
                Self::Shared(shared) => {
                    if let Some(slices) = Rc::get_mut(shared) {
                        slices.clear();
                    } else {
                        *self = Self::default();
                    }
                }
            }
            return;
        }
        match self {
            Self::Inline(slices) => {
                if caps.intersects(NodeCapabilities::POINTER_INPUT) && slices.is_empty() {
                    let mut shared = Rc::new(ModifierNodeSlices::default());
                    if let Some(target) = Rc::get_mut(&mut shared) {
                        collect_modifier_slices_into(chain, target, parts, density);
                    }
                    if slices_need_shared_rc(&shared) {
                        *self = Self::Shared(shared);
                    } else if let Ok(inline) = Rc::try_unwrap(shared) {
                        *slices = inline;
                    }
                } else {
                    collect_modifier_slices_into(chain, slices, parts, density);
                    if slices_need_shared_rc(slices) {
                        let owned = std::mem::take(slices);
                        *self = Self::Shared(Rc::new(owned));
                    }
                }
            }
            Self::Shared(shared) => {
                if let Some(slices) = Rc::get_mut(shared) {
                    collect_modifier_slices_into(chain, slices, parts, density);
                } else {
                    let mut fresh = ModifierNodeSlices::default();
                    collect_modifier_slices_into(chain, &mut fresh, parts, density);
                    *self = if slices_need_shared_rc(&fresh) {
                        Self::Shared(Rc::new(fresh))
                    } else {
                        Self::Inline(fresh)
                    };
                }
            }
        }
    }
}

fn slices_need_shared_rc(slices: &ModifierNodeSlices) -> bool {
    !slices.pointer_inputs().is_empty() || slices.pointer_icon().is_some()
}

/// A layout node's [`ModifierNodeSlices`]: borrowed from the node when they
/// are current, or collected for this read alone when its chain changed
/// after the last collection.
pub struct ModifierSlicesRef<'a>(SlicesRead<'a>);

enum SlicesRead<'a> {
    Held(&'a SlicesStorage),
    Aside(Rc<ModifierNodeSlices>),
}

impl Deref for ModifierSlicesRef<'_> {
    type Target = ModifierNodeSlices;

    #[inline]
    fn deref(&self) -> &Self::Target {
        match &self.0 {
            SlicesRead::Held(storage) => storage.as_slices(),
            SlicesRead::Aside(slices) => slices,
        }
    }
}

// What a layout node's slices are collected from.
pub(crate) struct SlicesSource<'a> {
    pub(crate) chain: &'a ModifierNodeChain,
    pub(crate) parts: &'a Rc<LayoutParts>,
    pub(crate) density: f32,
}

impl ModifierSlicesRef<'_> {
    pub(crate) fn aside(source: &SlicesSource<'_>) -> Self {
        Self(SlicesRead::Aside(collect_slices_aside(source)))
    }

    /// The shared `Rc` that holds the slices, when they live in one: a node
    /// whose slices hit-test keeps them shared.
    #[inline]
    pub fn shared(&self) -> Option<&Rc<ModifierNodeSlices>> {
        match &self.0 {
            SlicesRead::Held(SlicesStorage::Shared(shared)) | SlicesRead::Aside(shared) => {
                Some(shared)
            }
            SlicesRead::Held(SlicesStorage::Inline(_)) => None,
        }
    }
}

// Collects the slices for one read of a node whose snapshot is stale, leaving
// the snapshot as it is.
#[cold]
#[inline(never)]
pub(crate) fn collect_slices_aside(source: &SlicesSource<'_>) -> Rc<ModifierNodeSlices> {
    let mut slices = ModifierNodeSlices::default();
    collect_modifier_slices_into(
        source.chain,
        &mut slices,
        Some(source.parts),
        source.density,
    );
    Rc::new(slices)
}

// A node's modifier slices, and whether its chain changed after they were
// collected. Most nodes have no pointer handlers and keep their slices inline
// without an `Rc` allocation; nodes that hit-test or whose caller requests an
// owned snapshot promote to a shared `Rc`.
pub(crate) struct SlicesSnapshot {
    storage: SlicesStorage,
    stale: Cell<bool>,
}

impl Default for SlicesSnapshot {
    fn default() -> Self {
        Self {
            storage: SlicesStorage::default(),
            stale: Cell::new(true),
        }
    }
}

impl SlicesSnapshot {
    #[inline]
    pub(crate) fn is_stale(&self) -> bool {
        self.stale.get()
    }

    // Marks the slices stale: the next read collects them.
    #[inline]
    pub(crate) fn mark_stale(&self) {
        self.stale.set(true);
    }

    // Collects the slices of `source` when they are stale.
    #[inline]
    pub(crate) fn update<'a>(&mut self, source: impl FnOnce() -> SlicesSource<'a>) {
        if self.stale.get() {
            self.storage.collect(&source());
            self.stale.set(false);
        }
    }

    // The slices as last collected.
    #[inline]
    pub(crate) fn borrow(&self) -> ModifierSlicesRef<'_> {
        self.storage.borrow()
    }

    #[inline]
    pub(crate) fn get(&mut self) -> Rc<ModifierNodeSlices> {
        self.storage.get()
    }
}

fn collect_packed_modifier_slices(
    packed: crate::modifier::packed::Packed,
    slices: &mut ModifierNodeSlices,
    parts: Option<&Rc<LayoutParts>>,
    density: f32,
    has_layout: bool,
) {
    if let Some((color, radius, ordinal)) = packed.try_single_srgb_background() {
        slices.primary.set_single_draw(DrawCommand::Background(
            crate::BackgroundDraw::from_srgb_placed(color, radius, parts, ordinal),
        ));
        return;
    }
    let mut backgrounds = Backgrounds::default();
    let mut layers = LayerTrack::default();
    let mut padding = EdgeInsets::default();
    let mut layout_ordinal = 0_usize;

    packed.for_each_slice_op(|modifier_index, op| match op {
        crate::modifier::packed::PackedSliceOp::Background(color) => {
            let site = PlainSite {
                parts,
                ordinal: layout_ordinal,
                padding,
                displaceable: has_layout,
                modifier_index,
            };
            backgrounds.push(color, site.coordinator(), slices);
            layers.note_draw();
        }
        crate::modifier::packed::PackedSliceOp::Corner(shape) => {
            backgrounds.shape(shape);
            slices.set_corner_shape(backgrounds.last_shape);
        }
        crate::modifier::packed::PackedSliceOp::ClipToBounds => {
            let site = PlainSite {
                parts,
                ordinal: layout_ordinal,
                padding,
                displaceable: has_layout,
                modifier_index,
            };
            backgrounds.take_clip_to_bounds(site, slices, &mut layers);
        }
        crate::modifier::packed::PackedSliceOp::Padding(insets) => {
            padding += crate::modifier_nodes::device_padding(insets, density);
            layout_ordinal += 1;
        }
        crate::modifier::packed::PackedSliceOp::OtherLayout => {
            layout_ordinal += 1;
        }
    });
    if backgrounds.slots.len() == 1
        && slices.primary.draw_len() == 0
        && slices.layer_depth() == 0
        && let Some(slot) = backgrounds.slots.pop()
    {
        slices
            .primary
            .push_draw(DrawCommand::Background(crate::BackgroundDraw::new(
                slot.color,
                slot.corner_shape,
                slot.coordinator,
            )));
    } else if !backgrounds.slots.is_empty() {
        slices.primary.reserve_draws_exact(backgrounds.slots.len());
        backgrounds.insert_into(slices);
        slices.primary.shrink_draws();
    } else if !slices.draw_commands().is_empty() {
        slices.primary.shrink_draws();
    }
}

#[inline]
fn chain_has_slice_work(chain: &ModifierNodeChain) -> bool {
    let caps = chain.capabilities();
    caps.intersects(
        NodeCapabilities::POINTER_INPUT | NodeCapabilities::DRAW | NodeCapabilities::LAYOUT,
    ) && (caps.intersects(NodeCapabilities::DRAW)
        || crate::modifier::packed_chain::packed_of_chain(chain).is_none())
}

fn collect_modifier_slices_into(
    chain: &ModifierNodeChain,
    slices: &mut ModifierNodeSlices,
    parts: Option<&Rc<LayoutParts>>,
    density: f32,
) {
    slices.clear();

    let caps = chain.capabilities();
    let has_pointer = caps.intersects(NodeCapabilities::POINTER_INPUT);
    let has_draw = caps.intersects(NodeCapabilities::DRAW);
    let has_layout = caps.intersects(NodeCapabilities::LAYOUT);

    if !has_pointer && !has_draw && !has_layout {
        return;
    }

    if let Some(packed) = crate::modifier::packed_chain::packed_of_chain(chain) {
        if has_draw {
            collect_packed_modifier_slices(packed, slices, parts, density, has_layout);
        }
        return;
    }
    if try_collect_single_text_slice(chain, caps, parts, slices) {
        return;
    }

    let mut backgrounds = Backgrounds::default();
    let mut indication: Option<IndicationSite> = None;
    let mut layers = LayerTrack::default();
    let mut padding = EdgeInsets::default();
    // The layout nodes walked so far: the index of the coordinator the next
    // draw belongs to, which is the next layout node's (or a layout node's
    // own) or, past the last one, the node's content.
    let mut layout_ordinal = 0_usize;

    for (modifier_index, node_ref) in chain.head_to_tail().enumerate() {
        let node_caps = node_ref.kind_set();

        if let Some((fns, words)) = node_ref.plain_words() {
            // A plain element is a background, a corner shape, a clip or a
            // layout modifier, whose coordinator the draws after it belong past.
            let site = PlainSite {
                parts,
                ordinal: layout_ordinal,
                padding,
                displaceable: has_layout,
                modifier_index,
            };
            if let Some(insets) = backgrounds.take_plain_words(
                (fns, words.as_slice(), node_caps),
                site,
                density,
                slices,
                &mut layers,
            ) {
                padding += insets;
                layout_ordinal += 1;
            }
            continue;
        }

        node_ref.with_node(|node| {
            let any = node.as_any();

            if has_pointer && node_caps.intersects(NodeCapabilities::POINTER_INPUT) {
                collect_pointer_input(node, any, slices);
            }

            if has_draw && node_caps.intersects(NodeCapabilities::DRAW) {
                let draw = PlainSite {
                    parts,
                    ordinal: layout_ordinal,
                    padding,
                    displaceable: has_layout,
                    modifier_index,
                };
                collect_draw_node(node, draw, slices, &mut indication, &mut layers);
            }

            // `InPlaceReach::of` names the layout elements whose values no
            // slice reads; a slice that reads one here takes it off that list.
            if has_layout && node_caps.intersects(NodeCapabilities::LAYOUT) {
                collect_layout_node(any, parts, (layout_ordinal, padding), slices);
                layout_ordinal += 1;
            }
        });
    }

    // Room for the indication and backgrounds at once so pushing the
    // indication does not spill to capacity 2 right before backgrounds grow it.
    let trailing = usize::from(indication.is_some()) + backgrounds.slots.len();
    if trailing > 0 {
        slices.primary.reserve_draws_exact(trailing);
        if let Some(site) = indication {
            site.place(&backgrounds, slices);
        }
        if !backgrounds.slots.is_empty() {
            backgrounds.insert_into(slices);
        }
    }
    // The slices stay for as long as the chain does, and so would the room
    // growth left past the commands. A collect into these again pushes as
    // many commands on rebuild so they fit without growing. Skip a 4 -> 3
    // shrink on spilled vectors so 3-draw nodes do not realloc on every build.
    slices.primary.shrink_draws();
}

fn try_collect_single_text_slice(
    chain: &ModifierNodeChain,
    caps: NodeCapabilities,
    parts: Option<&Rc<LayoutParts>>,
    slices: &mut ModifierNodeSlices,
) -> bool {
    if caps.contains(NodeCapabilities::POINTER_INPUT)
        || !caps.contains(NodeCapabilities::DRAW | NodeCapabilities::LAYOUT)
    {
        return false;
    }
    chain
        .with_single_node(|node| {
            let Some(text_node) = node.as_any().downcast_ref::<TextModifierNode>() else {
                return false;
            };
            if let Some(handle) = text_node.layout_handle() {
                slices.primary.set_single_text_placed0(handle, parts);
            }
            true
        })
        .unwrap_or(false)
}

#[cold]
#[inline(never)]
fn collect_pointer_input(node: &dyn ModifierNode, any: &dyn Any, slices: &mut ModifierNodeSlices) {
    if let Some(pointer_node) = node.as_pointer_input_node() {
        if let Some(handler) = pointer_node.pointer_input_handler() {
            slices.rare_mut().pointer_inputs.push(handler);
        }
        if let Some(sink) = pointer_node.layout_size_sink() {
            slices.rare_mut().pointer_input_sizes.push(sink);
        }
        collect_pointer_icon(any, slices);
    }
}

fn collect_layout_node(
    any: &dyn Any,
    parts: Option<&Rc<LayoutParts>>,
    (layout_ordinal, padding): (usize, EdgeInsets),
    slices: &mut ModifierNodeSlices,
) {
    let kind = Any::type_id(any);
    if let Some(text_node) = as_kind::<TextModifierNode>(any, kind) {
        if let Some(handle) = text_node.layout_handle() {
            slices.primary.set_text(TextSlice::text(
                handle,
                CoordinatorRect::new(parts, layout_ordinal, padding),
            ));
        }
    } else if let Some(motion_context_node) = as_kind::<MotionContextAnimatedNode>(any, kind) {
        let rare = slices.rare_mut();
        rare.motion_context_animated |= motion_context_node.is_active();
        rare.scrollable_container |= motion_context_node.handles_gestures();
    } else if let Some(translated_content_node) = as_kind::<TranslatedContentContextNode>(any, kind)
    {
        let rare = slices.rare_mut();
        rare.translated_content_context = translated_content_node.is_active();
        rare.translated_content_context_identity = Some(translated_content_node.identity());
        rare.translated_content_offset_reader = translated_content_node.content_offset_reader();
    } else if let Some(text_field_node) = as_kind::<TextFieldModifierNode>(any, kind) {
        collect_text_field_node(text_field_node, parts, (layout_ordinal, padding), slices);
    } else if kind == TypeId::of::<WindowRectReporterNode>()
        || kind == TypeId::of::<SelectableTextNode>()
    {
        collect_window_geometry_sink(
            any,
            // The text a selectable wraps is the layout node after it.
            (parts, layout_ordinal + 1, padding),
            slices,
        );
    }
}

pub(crate) type TextFieldSliceCollector =
    fn(&TextFieldModifierNode, CoordinatorRect, &mut ModifierNodeSlices);

#[cold]
#[inline(never)]
fn collect_text_field_node(
    text_field_node: &TextFieldModifierNode,
    parts: Option<&Rc<LayoutParts>>,
    (layout_ordinal, padding): (usize, EdgeInsets),
    slices: &mut ModifierNodeSlices,
) {
    let coordinator = CoordinatorRect::new(parts, layout_ordinal, padding);
    (text_field_node.collect_slice)(text_field_node, coordinator, slices);
}

#[cold]
#[inline(never)]
pub(crate) fn collect_text_field_slice(
    text_field_node: &TextFieldModifierNode,
    coordinator: CoordinatorRect,
    slices: &mut ModifierNodeSlices,
) {
    text_field_node.set_content_origin(coordinator.clone());
    slices.primary.set_text(TextSlice::Field(Rc::new(FieldText {
        content: text_field_node.shown_text(),
        style: text_field_node.style().clone(),
        layout: text_field_node.layout_handle(),
        pan: text_field_node.text_pan_resolver(),
        coordinator,
    })));
    slices.rare_mut().text_window = Some(text_field_node.window_sink());
}

/// The chain's backgrounds as the walk finds them. Each draws at its place in
/// the draw order, in its coordinator's rect, as Compose draws every
/// background of a chain; a corner shape shapes the nearest background
/// before it, or the next one when none comes before.
#[derive(Default)]
struct Backgrounds {
    slots: SmallVec<[BackgroundSlot; 2]>,
    pending_shape: Option<RoundedCornerShape>,
    last_shape: Option<RoundedCornerShape>,
}

// Where a plain element sits in the walk of its chain: the coordinator the
// draws at it belong to, which is `ordinal` under `padding`, whether a
// layout modifier of the chain may displace them, and its entry.
#[derive(Clone, Copy)]
struct PlainSite<'a> {
    parts: Option<&'a Rc<LayoutParts>>,
    ordinal: usize,
    padding: EdgeInsets,
    displaceable: bool,
    modifier_index: usize,
}

impl PlainSite<'_> {
    fn coordinator(&self) -> CoordinatorRect {
        CoordinatorRect::new(self.parts, self.ordinal, self.padding)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ActiveLayer {
    #[default]
    None,
    OffsetOnly,
    Layer,
}

#[derive(Clone, Copy, Default)]
struct LayerTrack {
    active: ActiveLayer,
    draws_since_open: bool,
}

impl LayerTrack {
    fn note_draw(&mut self) {
        if self.active != ActiveLayer::None {
            self.draws_since_open = true;
        }
    }

    fn split_if_drawn(&mut self, slices: &mut ModifierNodeSlices) {
        if self.active != ActiveLayer::None && self.draws_since_open {
            slices.split_layer();
            self.active = ActiveLayer::None;
            self.draws_since_open = false;
        }
    }

    fn split_for_offset(&mut self, slices: &mut ModifierNodeSlices) {
        let must_split = self.active == ActiveLayer::Layer
            || (self.active == ActiveLayer::OffsetOnly && self.draws_since_open);
        if must_split {
            slices.split_layer();
            self.active = ActiveLayer::None;
            self.draws_since_open = false;
        }
    }
}

struct BackgroundSlot {
    color: crate::modifier::Color,
    coordinator: CoordinatorRect,
    insert_index: usize,
    layer_depth: usize,
    corner_shape: Option<RoundedCornerShape>,
}

impl Backgrounds {
    fn push(
        &mut self,
        color: crate::modifier::Color,
        coordinator: CoordinatorRect,
        slices: &ModifierNodeSlices,
    ) {
        let corner_shape = self.pending_shape.take();
        self.slots.push(BackgroundSlot {
            color,
            coordinator,
            insert_index: slices.primary.draw_len(),
            layer_depth: slices.layer_depth(),
            corner_shape,
        });
    }

    // Takes in the plain element at `node_ref`: a background, which draws
    // in the rect of the coordinator at `site`, a corner shape, a clip to
    // that coordinator's bounds, or a layout modifier, whose insets at
    // `density` it returns, zero for all but a padding. `None` for a node.
    fn take_plain_words(
        &mut self,
        (fns, words, caps): (&cranpose_foundation::PlainFns, &[u32], NodeCapabilities),
        site: PlainSite<'_>,
        density: f32,
        slices: &mut ModifierNodeSlices,
        layers: &mut LayerTrack,
    ) -> Option<EdgeInsets> {
        if caps.intersects(NodeCapabilities::DRAW) {
            if let Some(background) = fns.read::<BackgroundElement>(words) {
                self.push(background.color(), site.coordinator(), slices);
                layers.note_draw();
            } else if let Some(shape) = fns.read::<CornerShapeElement>(words) {
                self.shape(shape.shape());
                slices.set_corner_shape(self.last_shape);
            } else if fns.read::<ClipToBoundsElement>(words).is_some() {
                self.take_clip_to_bounds(site, slices, layers);
            }
        }
        caps.contains(NodeCapabilities::LAYOUT)
            .then(|| match fns.read::<PaddingElement>(words) {
                Some(element) => crate::modifier_nodes::device_padding(element.padding(), density),
                None => EdgeInsets::default(),
            })
    }

    // The surface that a clickable's indication covers: the rect and shape of
    // the chain's last background, which is the control's face, or the
    // clickable's `own` rect with the chain's last shape when no background
    // draws.
    fn surface(&self, own: CoordinatorRect) -> crate::BackgroundDraw {
        match self.slots.last() {
            Some(slot) => crate::BackgroundDraw::new(
                slot.color,
                slot.corner_shape.or(self.last_shape),
                slot.coordinator.clone(),
            ),
            None => crate::BackgroundDraw::new(
                crate::modifier::Color::TRANSPARENT,
                self.last_shape.or(self.pending_shape),
                own,
            ),
        }
    }

    fn shape(&mut self, shape: RoundedCornerShape) {
        self.last_shape = Some(shape);
        match self.slots.last_mut() {
            Some(slot) => slot.corner_shape = Some(shape),
            None => self.pending_shape = Some(shape),
        }
    }

    #[cold]
    #[inline(never)]
    fn take_clip_to_bounds(
        &self,
        site: PlainSite<'_>,
        slices: &mut ModifierNodeSlices,
        layers: &mut LayerTrack,
    ) {
        layers.split_if_drawn(slices);
        if layers.active == ActiveLayer::OffsetOnly {
            slices.set_layer_coordinator(site.coordinator());
        }
        slices.layer_mut().clip_to_bounds = true;
        slices.set_corner_shape(self.last_shape);
        slices.enter_layer(|| site.coordinator());
        layers.active = ActiveLayer::Layer;
    }

    // Inserts every background at its place, the last first so the places
    // of those before it still hold.
    #[inline(never)]
    fn insert_into(&mut self, slices: &mut ModifierNodeSlices) {
        // Popped in place: an iterator that owns the slots would take a copy
        // of the whole inline list.
        while let Some(slot) = self.slots.pop() {
            let BackgroundSlot {
                color,
                coordinator,
                insert_index,
                layer_depth,
                corner_shape,
            } = slot;
            slices.insert_background_draw(
                insert_index,
                layer_depth,
                DrawCommand::Background(crate::BackgroundDraw::new(
                    color,
                    corner_shape,
                    coordinator,
                )),
            );
        }
    }
}

/// Where layout reports a node's window geometry: a scroll viewport's rect,
/// or the origin of a selectable text, whose content is `text`'s rect.
#[cold]
#[inline(never)]
fn collect_window_geometry_sink(
    any: &dyn Any,
    (parts, ordinal, padding): (Option<&Rc<LayoutParts>>, usize, EdgeInsets),
    slices: &mut ModifierNodeSlices,
) {
    if let Some(reporter) = any.downcast_ref::<WindowRectReporterNode>() {
        slices.rare_mut().viewport_window_rect = Some(reporter.window_rect_sink());
    }
    if let Some(selectable) = any.downcast_ref::<SelectableTextNode>() {
        slices.rare_mut().text_window = Some(selectable.geometry().window_sink());
        selectable
            .geometry()
            .set_content_origin(CoordinatorRect::new(parts, ordinal, padding));
    }
}

// A clickable of the chain: what its indication shows, and the clickable's
// own rect, which the indication covers when no background draws.
struct IndicationSite {
    look: Rc<ClickLook>,
    own: CoordinatorRect,
}

impl IndicationSite {
    // Draws the chain's indication over the control's surface, in front of its
    // content.
    #[cold]
    #[inline(never)]
    fn place(self, backgrounds: &Backgrounds, slices: &mut ModifierNodeSlices) {
        let Self { look, own } = self;
        let surface = backgrounds.surface(own);
        slices
            .primary
            .push_draw(DrawCommand::Overlay(Rc::new(move |scope| {
                if let Some(color) = look.color() {
                    surface.fill(scope, color);
                }
            })));
    }
}

// Collects what a draw-capable node contributes, drawn at `site`.
// A clickable leaves its indication in `indication`, which the walk places
// once it knows the chain's backgrounds.
fn collect_draw_node(
    node: &dyn ModifierNode,
    site: PlainSite<'_>,
    slices: &mut ModifierNodeSlices,
    indication: &mut Option<IndicationSite>,
    layers: &mut LayerTrack,
) {
    let any = node.as_any();
    // The node's type, asked once: each check below compares it, where a
    // downcast would ask the node again.
    let kind = Any::type_id(any);
    let draws_before = slices.primary.draw_len();
    if let Some(commands) = as_kind::<DrawCommandNode>(any, kind) {
        slices.primary.extend_draws(
            commands
                .observed_commands(site.modifier_index)
                .map(|command| placed_draw_command(command, site)),
        );
        if slices.primary.draw_len() > draws_before {
            layers.note_draw();
        }
        return;
    } else if let Some(clickable) = as_kind::<ClickableNode>(any, kind) {
        *indication = Some(IndicationSite {
            look: clickable.look(),
            own: site.coordinator(),
        });
    } else if let Some(z_index_node) = as_kind::<crate::modifier::z_index::ZIndexNode>(any, kind) {
        slices.rare_mut().z_index += z_index_node.z_index();
    } else if let Some(offset_node) = as_kind::<OffsetPxNode>(any, kind) {
        collect_offset_node(offset_node, site, slices, layers);
        return;
    } else if let Some(layer_node) = as_kind::<GraphicsLayerNode>(any, kind) {
        collect_graphics_layer_node(layer_node, site, slices, layers);
        return;
    }

    if let Some(draw_node) = node.as_draw_node() {
        collect_draw_closures(draw_node, site, slices);
        if slices.primary.draw_len() > draws_before {
            layers.note_draw();
        }
    }
}

#[cold]
#[inline(never)]
fn collect_offset_node(
    offset_node: &OffsetPxNode,
    site: PlainSite<'_>,
    slices: &mut ModifierNodeSlices,
    layers: &mut LayerTrack,
) {
    if offset_node.reads() == OffsetReads::WindowGeometry {
        slices.rare_mut().follows_window = true;
    }
    slices.push_placement_offset(offset_node.offset_resolver());
    layers.split_for_offset(slices);
    let layer_node = offset_node.layer();
    slices.push_graphics_layer(
        layer_node.layer_snapshot(),
        layer_node.layer_resolver(site.modifier_index),
    );
    slices.enter_layer(|| site.coordinator());
    layers.active = ActiveLayer::OffsetOnly;
}

#[cold]
#[inline(never)]
fn collect_graphics_layer_node(
    layer_node: &GraphicsLayerNode,
    site: PlainSite<'_>,
    slices: &mut ModifierNodeSlices,
    layers: &mut LayerTrack,
) {
    layers.split_if_drawn(slices);
    if layers.active == ActiveLayer::OffsetOnly {
        slices.set_layer_coordinator(site.coordinator());
    }
    slices.push_graphics_layer(
        layer_node.layer_snapshot(),
        layer_node.layer_resolver(site.modifier_index),
    );
    slices.enter_layer(|| site.coordinator());
    layers.active = ActiveLayer::Layer;
}

// `any` as a `T` when its type `kind` is `T`.
fn as_kind<T: Any>(any: &dyn Any, kind: TypeId) -> Option<&T> {
    if kind == TypeId::of::<T>() {
        any.downcast_ref::<T>()
    } else {
        None
    }
}

/// A draw node's behind and overlay closures, or what its `draw` records
/// when it has no overlay closure.
#[inline(never)]
fn collect_draw_closures(
    draw_node: &dyn cranpose_foundation::DrawModifierNode,
    site: PlainSite<'_>,
    slices: &mut ModifierNodeSlices,
) {
    if let Some(closure) = draw_node.create_behind_draw_closure() {
        slices
            .primary
            .push_draw(placed_draw_command(DrawCommand::Behind(closure), site));
    }
    if let Some(closure) = draw_node.create_draw_closure() {
        slices
            .primary
            .push_draw(placed_draw_command(DrawCommand::Overlay(closure), site));
    }
}

/// `command` drawn where Compose draws a draw modifier: in its coordinator's
/// rect, sized to it, with what it records moved to that rect.
fn placed_draw_command(command: DrawCommand, site: PlainSite<'_>) -> DrawCommand {
    if !site.displaceable {
        return command;
    }
    placed_draw_command_displaced(command, site)
}

#[inline(never)]
fn placed_draw_command_displaced(command: DrawCommand, site: PlainSite<'_>) -> DrawCommand {
    match command {
        DrawCommand::Behind(draw) => {
            DrawCommand::Behind(wrap_placed_draw(draw, site.coordinator()))
        }
        DrawCommand::WithContent(draw) => {
            DrawCommand::WithContent(wrap_placed_draw(draw, site.coordinator()))
        }
        DrawCommand::Overlay(draw) => {
            DrawCommand::Overlay(wrap_placed_draw(draw, site.coordinator()))
        }
        // A background sits in its own coordinator's rect already.
        background @ DrawCommand::Background(_) => background,
    }
}

fn wrap_placed_draw(
    draw: crate::draw::DrawCommandFn,
    coordinator: CoordinatorRect,
) -> crate::draw::DrawCommandFn {
    Rc::new(move |scope: &mut cranpose_ui_graphics::DrawScopeDefault| {
        use cranpose_ui_graphics::DrawScope as _;

        let insets = coordinator.insets(scope.size());
        if insets.is_zero() {
            draw(scope);
        } else {
            scope.draw_inset(insets, |inner| draw(inner));
        }
    })
}

/// Collects modifier node slices by instantiating a temporary node chain from a [`Modifier`].
pub fn collect_slices_from_modifier(modifier: &Modifier) -> ModifierNodeSlices {
    let mut handle = ModifierChainHandle::new();
    let _ = handle.update(modifier);
    collect_modifier_slices(handle.chain()).with_chain_guard(handle)
}
