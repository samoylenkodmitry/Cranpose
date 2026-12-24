//! The measure of a chain whose layout modifiers are all plain elements that
//! this module knows: constraints on the way in, then size, content offset,
//! alignment lines and hold on the way out, each link once a way.

use cranpose_foundation::{PLAIN_WORDS_MAX, PlainElement, PlainLayout};
use cranpose_ui_layout::{AlignmentLines, Constraints, ConstraintsHold, WrappedHold};
use smallvec::SmallVec;

use super::{
    apparent_size::Centered,
    coordinator_node::{CoordinatorNodes, DirectLayoutKind, Source},
};
use crate::{
    modifier::{Point, Size},
    modifier_nodes::{
        FillElement, FractionalOffsetElement, OffsetElement, PaddingElement, SizeElement,
    },
};

type Words = [u32; PLAIN_WORDS_MAX];

// The links whose holds make the hold of the chain, counted from the
// outermost one. A link that reads nothing of what its content holds for ends
// them: the links inside it and the measure policy are then not asked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HeldLinks {
    AllAndPolicy,
    Outer(usize),
}

// The constraints of a direct chain, from the node's own to the ones of its
// measure policy.
pub(super) struct DirectEntry {
    outer: Constraints,
    // What each link inside the outermost one was given.
    between: SmallVec<[Constraints; 3]>,
    pub(super) inner: Constraints,
    density: f32,
    held: HeldLinks,
}

impl DirectEntry {
    pub(super) fn through(
        nodes: &CoordinatorNodes,
        constraints: Constraints,
        density: f32,
        held: HeldLinks,
    ) -> Self {
        let mut entry = Self {
            outer: constraints,
            between: SmallVec::new(),
            inner: constraints,
            density,
            held,
        };
        match nodes {
            CoordinatorNodes::OneDirect { kind, words, .. } => entry.enter(0, *kind, words),
            CoordinatorNodes::TwoDirect(pair) => {
                for index in 0..2 {
                    if index > 0 {
                        entry.between.push(entry.inner);
                    }
                    let (kind, words) = pair.unpack(index);
                    entry.enter(index, kind, &words);
                }
            }
            CoordinatorNodes::Many(nodes) => {
                for (index, node) in nodes.iter().enumerate() {
                    if index > 0 {
                        entry.between.push(entry.inner);
                    }
                    if let Source::Direct { kind, words, .. } = &node.source {
                        entry.enter(index, *kind, words);
                    }
                }
            }
            _ => {}
        }
        entry
    }

    pub(super) fn asks_policy_hold(&self) -> bool {
        self.held == HeldLinks::AllAndPolicy
    }

    // Whether the hold of link `index` is read, with the density of the pass.
    #[inline]
    fn asks(&self, index: usize) -> (bool, f32) {
        let asked = match self.held {
            HeldLinks::AllAndPolicy => true,
            HeldLinks::Outer(links) => index < links,
        };
        (asked, self.density)
    }

    // What link `index` was given.
    #[inline]
    fn given(&self, index: usize) -> &Constraints {
        index
            .checked_sub(1)
            .and_then(|index| self.between.get(index))
            .unwrap_or(&self.outer)
    }

    fn enter(&mut self, index: usize, kind: DirectLayoutKind, words: &Words) {
        let outer = self.inner;
        let holds_alone = match kind {
            DirectLayoutKind::Padding => {
                self.inner = PaddingElement::from_words(words).inner_constraints_prepared(outer);
                false
            }
            DirectLayoutKind::Fill => {
                let fill = FillElement::from_words(words);
                self.inner = fill.inner_constraints(outer, self.density);
                fill.holds_alone(outer)
            }
            DirectLayoutKind::Size => {
                let size = SizeElement::from_words(words);
                self.inner = size.inner_constraints_prepared(outer);
                size.holds_alone()
            }
            DirectLayoutKind::Offset
            | DirectLayoutKind::FractionalOffset
            | DirectLayoutKind::PassThrough
            | DirectLayoutKind::Unsupported => false,
        };
        if holds_alone && self.held == HeldLinks::AllAndPolicy {
            self.held = HeldLinks::Outer(index + 1);
        }
    }
}

// What the measure policy measured inside a direct chain and, once the links
// have let it out, what the chain measured.
pub(super) struct DirectMeasure {
    pub(super) size: Size,
    // Where the content of the innermost link left so far stands.
    pub(super) content_offset: Point,
    pub(super) alignment_lines: AlignmentLines,
    pub(super) hold: Option<ConstraintsHold>,
    // Whether a link inside the outermost one got another size or offset.
    pub(super) moved: bool,
}

impl DirectMeasure {
    pub(super) fn of_policy(
        size: Size,
        alignment_lines: AlignmentLines,
        hold: Option<ConstraintsHold>,
    ) -> Self {
        Self {
            size,
            content_offset: Point::default(),
            alignment_lines,
            hold,
            moved: false,
        }
    }

    // Centers what the policy measured on the size that keeps `constraints`,
    // which the policy may have broken. The links around it, none a required
    // size, then keep theirs.
    #[inline(never)]
    pub(super) fn center_on(&mut self, constraints: Constraints, density: f32) {
        if let Some(centered) = Centered::of(self.size, constraints, density) {
            self.size = centered.size;
            self.move_content(centered.offset);
        }
    }

    pub(super) fn leave(&mut self, nodes: &CoordinatorNodes, entry: &DirectEntry) {
        let mut inner = &entry.inner;
        match nodes {
            CoordinatorNodes::OneDirect { kind, words, .. } => {
                self.leave_link((*kind, words), (&entry.outer, inner), entry.asks(0));
            }
            CoordinatorNodes::TwoDirect(pair) => {
                for index in (0..2).rev() {
                    let (kind, words) = pair.unpack(index);
                    let outer = entry.given(index);
                    self.leave_link((kind, &words), (outer, inner), entry.asks(index));
                    if index == 1 {
                        self.moved |= pair.inner_measured_size().replace(self.size) != self.size;
                    }
                    inner = outer;
                }
            }
            CoordinatorNodes::Many(nodes) => {
                for (index, node) in nodes.iter().enumerate().rev() {
                    let outer = entry.given(index);
                    if let Source::Direct { kind, words, .. } = &node.source {
                        self.leave_link((*kind, words), (outer, inner), entry.asks(index));
                    }
                    if index > 0 {
                        self.moved |= node.measured_size.replace(self.size) != self.size;
                    }
                    let offset = self.content_offset;
                    self.moved |= node.accumulated_offset.replace(offset) != offset;
                    inner = outer;
                }
            }
            _ => {}
        }
    }

    // Lets the measure out through one link, given `outer` and giving `inner`
    // to its content. `asked`: whether the hold of the link is read.
    fn leave_link(
        &mut self,
        (kind, words): (DirectLayoutKind, &Words),
        (outer, inner): (&Constraints, &Constraints),
        (asked, density): (bool, f32),
    ) {
        match kind {
            DirectLayoutKind::Padding => {
                let padding = PaddingElement::from_words(words);
                let (size, offset) = padding.place_size_prepared(*outer, self.size);
                self.wrap(&padding, outer, size, (asked, density));
                self.move_content(offset);
            }
            DirectLayoutKind::Fill => {
                let fill = FillElement::from_words(words);
                let size = fill.place_size(*outer, *inner, self.size);
                self.wrap(&fill, outer, size, (asked, density));
            }
            DirectLayoutKind::Size => {
                let element = SizeElement::from_words(words);
                let size = element.place_size_prepared(*inner, self.size);
                self.wrap(&element, outer, size, (asked, density));
            }
            DirectLayoutKind::Offset => {
                self.move_content(OffsetElement::from_words(words).placed_prepared());
            }
            DirectLayoutKind::FractionalOffset => {
                let offset = FractionalOffsetElement::from_words(words).offset_for(self.size);
                self.move_content(offset);
            }
            DirectLayoutKind::PassThrough | DirectLayoutKind::Unsupported => {}
        }
    }

    #[inline]
    fn wrap(
        &mut self,
        element: &impl PlainLayout,
        outer: &Constraints,
        size: Size,
        (asked, density): (bool, f32),
    ) {
        if asked {
            let wrapped = WrappedHold {
                size: self.size,
                hold: self.hold,
            };
            self.hold = element.measure_hold(density, *outer, size, wrapped);
        }
        self.size = size;
    }

    #[inline]
    fn move_content(&mut self, by: Point) {
        self.content_offset.x += by.x;
        self.content_offset.y += by.y;
        if by.y != 0.0 {
            self.alignment_lines = self.alignment_lines.translated(by.y);
        }
    }
}
