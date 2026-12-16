// Inline storage for the common single-draw, text, and draw+text cases of
// `ModifierNodeSlices`. Spills to a boxed struct only for several draws.

use std::rc::Rc;

use smallvec::SmallVec;

use super::FieldText;
use crate::{
    draw::DrawCommand,
    modifier::{
        Rect, Size,
        coordinator_rect::{CompactCoordinatorRect, CoordinatorRect},
    },
    text_modifier_node::TextPreparedLayoutHandle,
};

#[derive(Clone, Default)]
pub(super) struct MultiSlice {
    draw_commands: SmallVec<[DrawCommand; 2]>,
    text: Option<TextSlice>,
}

#[derive(Clone, Default)]
pub(super) enum PrimarySlice {
    #[default]
    Empty,
    OneDraw(DrawCommand),
    Text(TextSlice),
    DrawAndText {
        draw: DrawCommand,
        text: TextSlice,
    },
    Many(Box<MultiSlice>),
}

const _: () = assert!(
    size_of::<PrimarySlice>() <= 48,
    "PrimarySlice stays at most 48 B"
);

impl PrimarySlice {
    #[inline]
    pub(super) fn draw_commands(&self) -> &[DrawCommand] {
        match self {
            Self::Empty | Self::Text(_) => &[],
            Self::OneDraw(command) | Self::DrawAndText { draw: command, .. } => {
                std::slice::from_ref(command)
            }
            Self::Many(multi) => &multi.draw_commands,
        }
    }

    #[inline]
    pub(super) fn draw_len(&self) -> usize {
        match self {
            Self::Empty | Self::Text(_) => 0,
            Self::OneDraw(_) | Self::DrawAndText { .. } => 1,
            Self::Many(multi) => multi.draw_commands.len(),
        }
    }

    pub(super) fn draw_capacity(&self) -> usize {
        match self {
            Self::Empty | Self::Text(_) => 0,
            Self::OneDraw(_) | Self::DrawAndText { .. } => 1,
            Self::Many(multi) => multi.draw_commands.capacity(),
        }
    }

    pub(super) fn draw_heap_capacity(&self) -> usize {
        match self {
            Self::Empty | Self::Text(_) | Self::OneDraw(_) | Self::DrawAndText { .. } => 0,
            Self::Many(multi) => {
                if multi.draw_commands.spilled() {
                    multi.draw_commands.capacity()
                } else {
                    0
                }
            }
        }
    }

    #[inline]
    pub(super) fn text(&self) -> Option<&TextSlice> {
        match self {
            Self::Empty | Self::OneDraw(_) => None,
            Self::Text(text) | Self::DrawAndText { text, .. } => Some(text),
            Self::Many(multi) => multi.text.as_ref(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::OneDraw(_) | Self::Text(_) | Self::DrawAndText { .. } => false,
            Self::Many(multi) => multi.draw_commands.is_empty() && multi.text.is_none(),
        }
    }

    pub(super) fn clear(&mut self) {
        match self {
            Self::Empty => {}
            Self::OneDraw(_) | Self::Text(_) | Self::DrawAndText { .. } => *self = Self::Empty,
            Self::Many(multi) => {
                multi.draw_commands.clear();
                multi.text = None;
            }
        }
    }

    fn promote_many(&mut self, min_draw_cap: usize) -> &mut MultiSlice {
        if let Self::Many(multi) = self {
            return multi;
        }
        let mut multi = MultiSlice::default();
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
            Self::Text(text) => {
                if min_draw_cap > 0 {
                    multi.draw_commands.reserve_exact(min_draw_cap);
                }
                multi.text = Some(text);
            }
            Self::DrawAndText { draw, text } => {
                multi.draw_commands.reserve_exact(min_draw_cap.max(1));
                multi.draw_commands.push(draw);
                multi.text = Some(text);
            }
            Self::Many(_) => unreachable!(),
        }
        *self = Self::Many(Box::new(multi));
        match self {
            Self::Many(multi) => multi,
            _ => unreachable!(),
        }
    }

    pub(super) fn set_text(&mut self, text: TextSlice) {
        match self {
            Self::Empty | Self::Text(_) => *self = Self::Text(text),
            Self::OneDraw(_) => {
                let Self::OneDraw(draw) = std::mem::take(self) else {
                    unreachable!();
                };
                *self = Self::DrawAndText { draw, text };
            }
            Self::DrawAndText { text: slot, .. } => *slot = text,
            Self::Many(multi) => {
                multi.text = Some(text);
            }
        }
    }

    pub(super) fn reserve_draws_exact(&mut self, additional: usize) {
        if additional == 0 {
            return;
        }
        match self {
            Self::Empty | Self::Text(_) if additional == 1 => {}
            Self::Many(multi) => {
                let target = multi.draw_commands.len().saturating_add(additional);
                if target > 1 {
                    multi.draw_commands.reserve_exact(additional);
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
            Self::Text(_) => {
                let Self::Text(text) = std::mem::take(self) else {
                    unreachable!();
                };
                *self = Self::DrawAndText {
                    draw: command,
                    text,
                };
            }
            Self::OneDraw(_) | Self::DrawAndText { .. } => {
                self.promote_many(2).draw_commands.push(command);
            }
            Self::Many(multi) => {
                multi.draw_commands.push(command);
            }
        }
    }

    pub(super) fn insert_draw(&mut self, index: usize, command: DrawCommand) {
        if matches!(self, Self::Empty | Self::Text(_)) {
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
        let Self::Many(multi) = self else {
            return;
        };
        match (multi.draw_commands.len(), multi.text.is_some()) {
            (0, false) => *self = Self::Empty,
            (0, true) => {
                if let Some(text) = multi.text.take() {
                    *self = Self::Text(text);
                }
            }
            (1, false) => {
                if let Some(command) = multi.draw_commands.pop() {
                    *self = Self::OneDraw(command);
                }
            }
            (1, true) => {
                if let (Some(draw), Some(text)) = (multi.draw_commands.pop(), multi.text.take()) {
                    *self = Self::DrawAndText { draw, text };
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
// uniform padding fit inline in 24 B via `CompactCoordinatorRect`, allowing
// `PrimarySlice::DrawAndText` to fit in 48 B.
#[derive(Clone)]
pub(super) enum TextSlice {
    Text {
        layout: TextPreparedLayoutHandle,
        coordinator: CompactCoordinatorRect,
    },
    InsetText(Box<InsetTextSlice>),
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
    pub(super) fn text_layout(&self) -> Option<&TextPreparedLayoutHandle> {
        match self {
            Self::Text { layout, .. } => Some(layout),
            Self::InsetText(inset) => Some(&inset.layout),
            Self::Field(_) => None,
        }
    }

    pub(super) fn rect(&self, node_size: Size) -> Rect {
        match self {
            Self::Text { coordinator, .. } => coordinator.rect(node_size),
            Self::InsetText(inset) => inset.coordinator.rect(node_size),
            Self::Field(field) => field.coordinator.rect(node_size),
        }
    }
}
