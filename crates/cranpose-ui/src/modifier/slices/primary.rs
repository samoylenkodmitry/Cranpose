// Inline storage for the common single-draw and text cases of
// `ModifierNodeSlices`. Spills to a recycled boxed struct for draw+text or
// multiple draws so `PrimarySlice` stays 24 B and scrolling chips reuse
// allocations across frames.

use std::{
    cell::Ref,
    ops::{Deref, DerefMut},
    rc::{Rc, Weak},
};

use cranpose_ui_graphics::EdgeInsets;
use smallvec::SmallVec;

use super::{ExtraSlices, FieldText};
use crate::{
    draw::DrawCommand,
    modifier::{
        Rect, Size,
        coordinator_rect::{CompactCoordinatorRect, CoordinatorRect},
    },
    text_modifier_node::{TextModifierNode, TextPreparedLayoutHandle, TextSlabHandle},
    thread_state,
    widgets::nodes::LayoutParts,
};

const SPARE_MULTI_SLICES: usize = 64;

#[derive(Clone, Default)]
pub(crate) struct MultiSlice {
    draw_commands: SmallVec<[DrawCommand; 2]>,
    text: Option<TextSlice>,
}

// A `Box<MultiSlice>` returned to the thread's spare list on drop so
// transient draw+text nodes (e.g. scrolling chips) reuse their allocation.
pub(super) struct PooledMultiSlice(Option<Box<MultiSlice>>);

impl PooledMultiSlice {
    fn take() -> Self {
        let boxed = thread_state::with(|state| state.spare_multi_slices.borrow_mut().pop())
            .unwrap_or_default();
        Self(Some(boxed))
    }
}

impl Clone for PooledMultiSlice {
    fn clone(&self) -> Self {
        let mut copy = Self::take();
        copy.draw_commands.clone_from(&self.draw_commands);
        copy.text.clone_from(&self.text);
        copy
    }
}

impl Deref for PooledMultiSlice {
    type Target = MultiSlice;

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.0
            .as_deref()
            .expect("PooledMultiSlice is populated until Drop")
    }
}

impl DerefMut for PooledMultiSlice {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0
            .as_deref_mut()
            .expect("PooledMultiSlice is populated until Drop")
    }
}

impl Drop for PooledMultiSlice {
    #[cold]
    #[inline(never)]
    fn drop(&mut self) {
        let Some(mut boxed) = self.0.take() else {
            return;
        };
        boxed.draw_commands.clear();
        boxed.text = None;
        if boxed.draw_commands.spilled() {
            boxed.draw_commands.shrink_to_fit();
        }
        let _: Option<()> = thread_state::try_with(|state| {
            if let Ok(mut spares) = state.spare_multi_slices.try_borrow_mut()
                && spares.len() < SPARE_MULTI_SLICES
            {
                spares.push(boxed);
            }
        });
    }
}

#[derive(Clone, Default)]
pub(super) struct ExtraPrimarySlice {
    multi: MultiSlice,
    extra: ExtraSlices,
}

#[derive(Clone, Default)]
pub(super) enum PrimarySlice {
    #[default]
    Empty,
    OneDraw(DrawCommand),
    TextNode(TextPreparedLayoutHandle),
    TextSlabNode(TextSlabHandle),
    // Common zero-padding text coordinators stay <= 16 B so rustc packs them
    // into `DrawCommand`'s niche and keeps `PrimarySlice`, `ModifierNodeSlices`
    // and `SlicesStorage` at 24 B.
    TextPlaced0 {
        layout: TextPreparedLayoutHandle,
        parts: Weak<LayoutParts>,
    },
    TextPlaced1 {
        layout: TextPreparedLayoutHandle,
        parts: Weak<LayoutParts>,
    },
    TextPlaced2 {
        layout: TextPreparedLayoutHandle,
        parts: Weak<LayoutParts>,
    },
    TextPlaced3 {
        layout: TextPreparedLayoutHandle,
        parts: Weak<LayoutParts>,
    },
    TextInset(Box<InsetTextSlice>),
    TextField(Rc<FieldText>),
    Many(PooledMultiSlice),
    // Clips, graphics layers, pointer input, window geometry sinks and live
    // resolvers share one boxed cold payload with multi-draw/text storage so
    // `ModifierNodeSlices` and `SlicesStorage` stay 24 B.
    WithExtra(Box<ExtraPrimarySlice>),
}

const _: () = assert!(
    size_of::<PrimarySlice>() <= 24,
    "PrimarySlice stays at most 24 B"
);

#[derive(Clone, Copy)]
pub(super) enum TextSliceRef<'a> {
    Node(&'a TextPreparedLayoutHandle),
    Slab(&'a TextSlabHandle),
    Placed {
        layout: &'a TextPreparedLayoutHandle,
        parts: &'a Weak<LayoutParts>,
        ordinal: usize,
    },
    Compact {
        layout: &'a TextPreparedLayoutHandle,
        coordinator: &'a CompactCoordinatorRect,
    },
    Inset(&'a InsetTextSlice),
    Field(&'a FieldText),
}

impl<'a> TextSliceRef<'a> {
    #[inline]
    pub(super) fn borrow_text_node(self) -> Option<Ref<'a, TextModifierNode>> {
        match self {
            Self::Node(layout) | Self::Placed { layout, .. } | Self::Compact { layout, .. } => {
                Some(layout.borrow_node())
            }
            Self::Inset(inset) => Some(inset.layout.borrow_node()),
            Self::Slab(slab) => Some(slab.borrow_node()),
            Self::Field(_) => None,
        }
    }

    #[inline]
    pub(super) fn rect(self, node_size: Size) -> Rect {
        match self {
            Self::Node(_) | Self::Slab(_) => Rect {
                x: 0.0,
                y: 0.0,
                width: node_size.width,
                height: node_size.height,
            },
            Self::Placed { parts, ordinal, .. } => CompactCoordinatorRect::placed_rect(
                parts,
                ordinal,
                EdgeInsets::default(),
                node_size,
            ),
            Self::Compact { coordinator, .. } => coordinator.rect(node_size),
            Self::Inset(inset) => inset.coordinator.rect(node_size),
            Self::Field(field) => field.coordinator.rect(node_size),
        }
    }
}

impl PrimarySlice {
    #[inline]
    pub(super) fn extra(&self) -> Option<&ExtraSlices> {
        match self {
            Self::WithExtra(boxed) => Some(&boxed.extra),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn extra_if_present_mut(&mut self) -> Option<&mut ExtraSlices> {
        match self {
            Self::WithExtra(boxed) => Some(&mut boxed.extra),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn extra_mut(&mut self) -> &mut ExtraSlices {
        if let Self::WithExtra(boxed) = self {
            return &mut boxed.extra;
        }
        self.promote_extra()
    }

    fn from_text(text: TextSlice) -> Self {
        match text {
            TextSlice::Text {
                layout,
                coordinator: CompactCoordinatorRect::Node,
            } => Self::TextNode(layout),
            TextSlice::Text {
                layout,
                coordinator: CompactCoordinatorRect::Placed { parts, ordinal: 0 },
            } => Self::TextPlaced0 { layout, parts },
            TextSlice::Text {
                layout,
                coordinator: CompactCoordinatorRect::Placed { parts, ordinal: 1 },
            } => Self::TextPlaced1 { layout, parts },
            TextSlice::Text {
                layout,
                coordinator: CompactCoordinatorRect::Placed { parts, ordinal: 2 },
            } => Self::TextPlaced2 { layout, parts },
            TextSlice::Text {
                layout,
                coordinator: CompactCoordinatorRect::Placed { parts, ordinal: 3 },
            } => Self::TextPlaced3 { layout, parts },
            TextSlice::Text {
                layout,
                coordinator,
            } => Self::TextInset(Box::new(InsetTextSlice {
                layout,
                coordinator: coordinator.into_coordinator_rect(),
            })),
            TextSlice::InsetText(inset) => Self::TextInset(inset),
            TextSlice::SlabText(slab) => Self::TextSlabNode(slab),
            TextSlice::Field(field) => Self::TextField(field),
        }
    }

    fn into_text_slice(self) -> Option<TextSlice> {
        match self {
            Self::TextNode(layout) => Some(TextSlice::Text {
                layout,
                coordinator: CompactCoordinatorRect::Node,
            }),
            Self::TextSlabNode(slab) => Some(TextSlice::SlabText(slab)),
            Self::TextPlaced0 { layout, parts } => Some(TextSlice::Text {
                layout,
                coordinator: CompactCoordinatorRect::Placed { parts, ordinal: 0 },
            }),
            Self::TextPlaced1 { layout, parts } => Some(TextSlice::Text {
                layout,
                coordinator: CompactCoordinatorRect::Placed { parts, ordinal: 1 },
            }),
            Self::TextPlaced2 { layout, parts } => Some(TextSlice::Text {
                layout,
                coordinator: CompactCoordinatorRect::Placed { parts, ordinal: 2 },
            }),
            Self::TextPlaced3 { layout, parts } => Some(TextSlice::Text {
                layout,
                coordinator: CompactCoordinatorRect::Placed { parts, ordinal: 3 },
            }),
            Self::TextInset(inset) => Some(TextSlice::InsetText(inset)),
            Self::TextField(field) => Some(TextSlice::Field(field)),
            _ => None,
        }
    }

    #[inline]
    fn is_text_only(&self) -> bool {
        matches!(
            self,
            Self::TextNode(_)
                | Self::TextSlabNode(_)
                | Self::TextPlaced0 { .. }
                | Self::TextPlaced1 { .. }
                | Self::TextPlaced2 { .. }
                | Self::TextPlaced3 { .. }
                | Self::TextInset(_)
                | Self::TextField(_)
        )
    }

    #[cold]
    #[inline(never)]
    fn promote_extra(&mut self) -> &mut ExtraSlices {
        let mut multi = MultiSlice::default();
        match std::mem::take(self) {
            Self::Empty => {}
            Self::OneDraw(command) => multi.draw_commands.push(command),
            Self::Many(mut pooled) => {
                multi.draw_commands = std::mem::take(&mut pooled.draw_commands);
                multi.text = pooled.text.take();
            }
            Self::WithExtra(_) => unreachable!("promote_extra called on WithExtra"),
            text => multi.text = text.into_text_slice(),
        }
        *self = Self::WithExtra(Box::new(ExtraPrimarySlice {
            multi,
            extra: ExtraSlices::default(),
        }));
        match self {
            Self::WithExtra(boxed) => &mut boxed.extra,
            _ => unreachable!("just set WithExtra"),
        }
    }

    #[inline]
    pub(super) fn draw_commands(&self) -> &[DrawCommand] {
        match self {
            Self::OneDraw(command) => std::slice::from_ref(command),
            Self::Many(multi) => &multi.draw_commands,
            Self::WithExtra(boxed) => &boxed.multi.draw_commands,
            _ => &[],
        }
    }

    #[inline]
    pub(super) fn draw_len(&self) -> usize {
        match self {
            Self::OneDraw(_) => 1,
            Self::Many(multi) => multi.draw_commands.len(),
            Self::WithExtra(boxed) => boxed.multi.draw_commands.len(),
            _ => 0,
        }
    }

    pub(super) fn draw_capacity(&self) -> usize {
        match self {
            Self::OneDraw(_) => 1,
            Self::Many(multi) => multi.draw_commands.capacity(),
            Self::WithExtra(boxed) => boxed.multi.draw_commands.capacity(),
            _ => 0,
        }
    }

    pub(super) fn draw_heap_capacity(&self) -> usize {
        match self {
            Self::Many(multi) if multi.draw_commands.spilled() => multi.draw_commands.capacity(),
            Self::WithExtra(boxed) if boxed.multi.draw_commands.spilled() => {
                boxed.multi.draw_commands.capacity()
            }
            _ => 0,
        }
    }

    #[inline]
    pub(super) fn text(&self) -> Option<TextSliceRef<'_>> {
        match self {
            Self::Empty | Self::OneDraw(_) => None,
            Self::TextNode(layout) => Some(TextSliceRef::Node(layout)),
            Self::TextSlabNode(slab) => Some(TextSliceRef::Slab(slab)),
            Self::TextPlaced0 { layout, parts } => Some(TextSliceRef::Placed {
                layout,
                parts,
                ordinal: 0,
            }),
            Self::TextPlaced1 { layout, parts } => Some(TextSliceRef::Placed {
                layout,
                parts,
                ordinal: 1,
            }),
            Self::TextPlaced2 { layout, parts } => Some(TextSliceRef::Placed {
                layout,
                parts,
                ordinal: 2,
            }),
            Self::TextPlaced3 { layout, parts } => Some(TextSliceRef::Placed {
                layout,
                parts,
                ordinal: 3,
            }),
            Self::TextInset(inset) => Some(TextSliceRef::Inset(inset)),
            Self::TextField(field) => Some(TextSliceRef::Field(field)),
            Self::Many(multi) => multi.text.as_ref().map(TextSlice::as_ref),
            Self::WithExtra(boxed) => boxed.multi.text.as_ref().map(TextSlice::as_ref),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Many(multi) => multi.draw_commands.is_empty() && multi.text.is_none(),
            Self::WithExtra(boxed) => {
                boxed.multi.draw_commands.is_empty()
                    && boxed.multi.text.is_none()
                    && boxed.extra.is_empty()
            }
            _ => false,
        }
    }

    #[inline]
    pub(super) fn clear(&mut self) {
        match self {
            Self::Empty => {}
            Self::Many(multi) => {
                multi.draw_commands.clear();
                multi.text = None;
            }
            Self::WithExtra(boxed) => {
                boxed.multi.draw_commands.clear();
                boxed.multi.text = None;
                boxed.extra.clear();
            }
            _ => *self = Self::Empty,
        }
    }

    fn promote_many(&mut self, min_draw_cap: usize) -> &mut MultiSlice {
        match self {
            Self::Many(multi) => return multi,
            Self::WithExtra(boxed) => return &mut boxed.multi,
            _ => {}
        }
        let mut multi = PooledMultiSlice::take();
        match std::mem::take(self) {
            Self::Empty => {
                if min_draw_cap > 0 {
                    multi.draw_commands.reserve_exact(min_draw_cap);
                }
            }
            Self::OneDraw(command) => {
                multi.draw_commands.reserve_exact(min_draw_cap.max(1));
                multi.draw_commands.push(command);
            }
            Self::Many(_) | Self::WithExtra(_) => unreachable!(),
            text => {
                if min_draw_cap > 0 {
                    multi.draw_commands.reserve_exact(min_draw_cap);
                }
                multi.text = text.into_text_slice();
            }
        }
        *self = Self::Many(multi);
        match self {
            Self::Many(multi) => multi,
            _ => unreachable!(),
        }
    }

    #[inline]
    pub(super) fn set_single_slab_text(&mut self, slab: TextSlabHandle) {
        if matches!(self, Self::Empty) || self.is_text_only() {
            *self = Self::TextSlabNode(slab);
        } else {
            self.set_text(TextSlice::SlabText(slab));
        }
    }

    #[inline]
    pub(super) fn set_single_text_placed0(
        &mut self,
        layout: TextPreparedLayoutHandle,
        parts: Option<&Rc<LayoutParts>>,
    ) {
        if matches!(self, Self::Empty) {
            *self = match parts {
                Some(parts) => Self::TextPlaced0 {
                    layout,
                    parts: Rc::downgrade(parts),
                },
                None => Self::TextNode(layout),
            };
            return;
        }
        self.set_text(TextSlice::text(
            layout,
            CoordinatorRect::new(parts, 0, EdgeInsets::default()),
        ));
    }

    #[inline]
    pub(super) fn set_single_draw(&mut self, command: DrawCommand) {
        if matches!(self, Self::Empty) {
            *self = Self::OneDraw(command);
        } else {
            self.push_draw(command);
        }
    }

    pub(super) fn set_text(&mut self, text: TextSlice) {
        if matches!(self, Self::Empty) || self.is_text_only() {
            *self = Self::from_text(text);
            return;
        }
        match self {
            Self::OneDraw(_) => {
                self.promote_many(1).text = Some(text);
            }
            Self::Many(multi) => {
                multi.text = Some(text);
            }
            Self::WithExtra(boxed) => {
                boxed.multi.text = Some(text);
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn reserve_draws_exact(&mut self, additional: usize) {
        if additional == 0 {
            return;
        }
        match self {
            Self::Empty if additional == 1 => {}
            Self::Many(multi) => {
                let target = multi.draw_commands.len().saturating_add(additional);
                if target > 1 {
                    multi.draw_commands.reserve_exact(additional);
                }
            }
            Self::WithExtra(boxed) => {
                let target = boxed.multi.draw_commands.len().saturating_add(additional);
                if target > 2 {
                    boxed.multi.draw_commands.reserve_exact(additional);
                }
            }
            _ => {
                let total = self.draw_len().saturating_add(additional);
                self.promote_many(total);
            }
        }
    }

    pub(super) fn push_draw(&mut self, command: DrawCommand) {
        match self {
            Self::Empty => *self = Self::OneDraw(command),
            Self::OneDraw(_) => {
                self.promote_many(2).draw_commands.push(command);
            }
            Self::Many(multi) => {
                multi.draw_commands.push(command);
            }
            Self::WithExtra(boxed) => {
                boxed.multi.draw_commands.push(command);
            }
            _ => {
                self.promote_many(1).draw_commands.push(command);
            }
        }
    }

    pub(super) fn insert_draw(&mut self, index: usize, command: DrawCommand) {
        if matches!(self, Self::Empty) {
            self.push_draw(command);
            return;
        }
        let multi = self.promote_many(2);
        let index = index.min(multi.draw_commands.len());
        multi.draw_commands.insert(index, command);
    }

    pub(super) fn extend_draws(&mut self, iter: impl IntoIterator<Item = DrawCommand>) {
        let mut iter = iter.into_iter();
        let Some(first) = iter.next() else {
            return;
        };
        let Some(second) = iter.next() else {
            self.push_draw(first);
            return;
        };
        let (lower, _) = iter.size_hint();
        let total = self.draw_len().saturating_add(2).saturating_add(lower);
        let multi = self.promote_many(total);
        multi.draw_commands.reserve(2 + lower);
        multi.draw_commands.push(first);
        multi.draw_commands.push(second);
        multi.draw_commands.extend(iter);
    }

    pub(super) fn shrink_draws(&mut self) {
        if let Self::WithExtra(boxed) = self {
            let len = boxed.multi.draw_commands.len();
            if boxed.multi.draw_commands.spilled() && boxed.multi.draw_commands.capacity() > len + 1
            {
                boxed.multi.draw_commands.shrink_to_fit();
            }
            return;
        }
        let Self::Many(multi) = self else {
            return;
        };
        match (multi.draw_commands.len(), multi.text.is_some()) {
            (0, false) => *self = Self::Empty,
            (0, true) => {
                if let Some(text) = multi.text.take() {
                    *self = Self::from_text(text);
                }
            }
            (1, false) => {
                if let Some(command) = multi.draw_commands.pop() {
                    *self = Self::OneDraw(command);
                }
            }
            (len, _) if multi.draw_commands.capacity() > len + 1 => {
                multi.draw_commands.shrink_to_fit();
            }
            _ => {}
        }
    }
}

#[derive(Clone)]
pub(super) struct InsetTextSlice {
    pub(super) layout: TextPreparedLayoutHandle,
    pub(super) coordinator: CoordinatorRect,
}

// The text a node shows and the coordinator rect it draws in. Common zero and
// uniform padding fit inline in 24 B via `CompactCoordinatorRect`, for draw+text nodes.
#[derive(Clone)]
pub(super) enum TextSlice {
    Text {
        layout: TextPreparedLayoutHandle,
        coordinator: CompactCoordinatorRect,
    },
    InsetText(Box<InsetTextSlice>),
    SlabText(TextSlabHandle),
    Field(Rc<FieldText>),
}

const _: () = assert!(size_of::<TextSlice>() <= 24, "TextSlice stays at most 24 B");

impl TextSlice {
    pub(super) fn text(layout: TextPreparedLayoutHandle, coordinator: CoordinatorRect) -> Self {
        match coordinator.try_into_compact() {
            Ok(coordinator) => Self::Text {
                layout,
                coordinator,
            },
            Err(coordinator) => Self::InsetText(Box::new(InsetTextSlice {
                layout,
                coordinator,
            })),
        }
    }

    #[inline]
    pub(super) fn as_ref(&self) -> TextSliceRef<'_> {
        match self {
            Self::Text {
                layout,
                coordinator,
            } => TextSliceRef::Compact {
                layout,
                coordinator,
            },
            Self::InsetText(inset) => TextSliceRef::Inset(inset),
            Self::SlabText(slab) => TextSliceRef::Slab(slab),
            Self::Field(field) => TextSliceRef::Field(field),
        }
    }
}
