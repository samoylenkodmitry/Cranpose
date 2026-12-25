//! The measure of a chain whose layout modifiers are all plain elements that
//! this module knows: constraints on the way in, then size, content offset,
//! alignment lines and hold on the way out, each link once a way.

use cranpose_foundation::{PLAIN_WORDS_MAX, PlainElement, PlainLayout};
use cranpose_ui_layout::{
    AlignmentLines, Constraints, ConstraintsHold, Measurables, MeasurePolicy, WrappedHold,
};
use smallvec::SmallVec;

use super::{
    apparent_size::Centered,
    coordinator_node::{CoordinatorNodes, DirectLayoutKind, Source},
    policy_intrinsic,
};
use crate::{
    modifier::{Point, Size},
    modifier_nodes::{
        FillElement, FractionalOffsetElement, IntrinsicSizeElement, OffsetElement, PaddingElement,
        SizeElement,
    },
    widgets::nodes::IntrinsicKind,
};

type Words = [u32; PLAIN_WORDS_MAX];

// Whether a link or policy is asked for its measurement hold.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AskHold {
    Skip,
    Compute,
}

// How a single link affects the chain's hold traversal.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HoldStop {
    PassThrough,
    HoldsAlone,
    NoHold,
}

// The links whose holds make the hold of the chain, counted from the
// outermost one. A link that reads nothing of what its content holds for ends
// them: the links inside it and the measure policy are then not asked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HeldLinks {
    None,
    AllAndPolicy,
    Outer(usize),
}

impl HeldLinks {
    #[inline]
    pub(super) fn asks_policy(self) -> AskHold {
        if self == Self::AllAndPolicy {
            AskHold::Compute
        } else {
            AskHold::Skip
        }
    }

    #[inline]
    pub(super) fn asks(self, index: usize) -> AskHold {
        let asked = match self {
            Self::None => false,
            Self::AllAndPolicy => true,
            Self::Outer(links) => index < links,
        };
        if asked {
            AskHold::Compute
        } else {
            AskHold::Skip
        }
    }

    #[inline]
    pub(super) fn is_alone(self) -> bool {
        matches!(self, Self::Outer(_))
    }

    #[inline]
    pub(super) fn step(self, index: usize, stop: HoldStop) -> Self {
        if self != Self::AllAndPolicy {
            return self;
        }
        match stop {
            HoldStop::PassThrough => Self::AllAndPolicy,
            HoldStop::HoldsAlone => Self::Outer(index + 1),
            HoldStop::NoHold => Self::None,
        }
    }
}

// The leaf beneath a direct chain when an `IntrinsicSize` modifier or an
// intrinsic pass queries it.
#[derive(Clone, Copy)]
pub(super) enum DirectIntrinsicLeaf<'a> {
    Policy {
        policy: &'a dyn MeasurePolicy,
        measurables: Measurables<'a>,
    },
    Zero,
}

impl DirectIntrinsicLeaf<'_> {
    #[inline]
    fn intrinsic(self, kind: IntrinsicKind) -> f32 {
        match self {
            Self::Policy {
                policy,
                measurables,
            } => policy_intrinsic(policy, measurables, kind),
            Self::Zero => 0.0,
        }
    }
}

#[inline(never)]
pub(super) fn direct_intrinsic(
    nodes: &CoordinatorNodes,
    density: f32,
    leaf: DirectIntrinsicLeaf<'_>,
    kind: IntrinsicKind,
) -> f32 {
    direct_intrinsic_from(nodes, 0, density, leaf, kind)
}

fn direct_intrinsic_from(
    nodes: &CoordinatorNodes,
    index: usize,
    density: f32,
    leaf: DirectIntrinsicLeaf<'_>,
    kind: IntrinsicKind,
) -> f32 {
    let link = match nodes {
        CoordinatorNodes::OneDirect { kind, words, .. } if index == 0 => Some((*kind, *words)),
        CoordinatorNodes::TwoDirect(pair) if index < 2 => Some(pair.unpack(index)),
        CoordinatorNodes::Many(slice) => slice.get(index).map(|node| match &node.source {
            Source::Direct { kind, words, .. } => (*kind, *words),
            _ => (DirectLayoutKind::PassThrough, [0; PLAIN_WORDS_MAX]),
        }),
        _ => None,
    };
    let Some((link_kind, words)) = link else {
        return leaf.intrinsic(kind);
    };
    let next = |next_kind| direct_intrinsic_from(nodes, index + 1, density, leaf, next_kind);
    match link_kind {
        DirectLayoutKind::Padding => {
            let (along, across) =
                PaddingElement::from_words(&words).direct_intrinsic_axes(kind, density);
            next(kind.with_cross((kind.cross() - across).max(0.0))) + along
        }
        DirectLayoutKind::Fill => {
            let next_kind = FillElement::from_words(&words).direct_intrinsic_kind(kind, density);
            next(next_kind)
        }
        DirectLayoutKind::Size => {
            SizeElement::from_words(&words).direct_intrinsic(kind, density, next)
        }
        DirectLayoutKind::IntrinsicSize => {
            let next_kind = IntrinsicSizeElement::from_words(&words).transform_intrinsic(kind);
            next(next_kind)
        }
        DirectLayoutKind::Offset
        | DirectLayoutKind::FractionalOffset
        | DirectLayoutKind::PassThrough
        | DirectLayoutKind::Unsupported => next(kind),
    }
}

#[cold]
#[inline(never)]
fn enter_intrinsic_link(
    words: &Words,
    outer: Constraints,
    density: f32,
    (nodes, next_index, leaf): (&CoordinatorNodes, usize, DirectIntrinsicLeaf<'_>),
) -> Constraints {
    IntrinsicSizeElement::from_words(words).inner_constraints(outer, |kind| {
        direct_intrinsic_from(nodes, next_index, density, leaf, kind)
    })
}

#[inline]
fn enter_link(
    kind: DirectLayoutKind,
    words: &Words,
    outer: Constraints,
    density: f32,
    intrinsic_ctx: (&CoordinatorNodes, usize, DirectIntrinsicLeaf<'_>),
) -> (Constraints, HoldStop) {
    match kind {
        DirectLayoutKind::Padding => (
            PaddingElement::from_words(words).inner_constraints_prepared(outer),
            HoldStop::PassThrough,
        ),
        DirectLayoutKind::Fill => {
            let fill = FillElement::from_words(words);
            let inner = fill.inner_constraints(outer, density);
            let stop = if fill.holds_alone(outer) {
                HoldStop::HoldsAlone
            } else {
                HoldStop::PassThrough
            };
            (inner, stop)
        }
        DirectLayoutKind::Size => {
            let size = SizeElement::from_words(words);
            let inner = size.inner_constraints_prepared(outer);
            let stop = if size.holds_alone() {
                HoldStop::HoldsAlone
            } else {
                HoldStop::PassThrough
            };
            (inner, stop)
        }
        DirectLayoutKind::IntrinsicSize => (
            enter_intrinsic_link(words, outer, density, intrinsic_ctx),
            HoldStop::NoHold,
        ),
        DirectLayoutKind::Offset
        | DirectLayoutKind::FractionalOffset
        | DirectLayoutKind::PassThrough
        | DirectLayoutKind::Unsupported => (outer, HoldStop::PassThrough),
    }
}

enum EntryBetween {
    Inline,
    OneMid(Constraints),
    Many(SmallVec<[Constraints; 3]>),
}

// The constraints of a direct chain, from the node's own to the ones of its
// measure policy. 1- and 2-link chains stay inline without touching `SmallVec`.
pub(super) struct DirectEntry {
    outer: Constraints,
    between: EntryBetween,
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
        leaf: DirectIntrinsicLeaf<'_>,
    ) -> Self {
        match nodes {
            CoordinatorNodes::OneDirect { kind, words, .. } => {
                let (inner, stop) =
                    enter_link(*kind, words, constraints, density, (nodes, 1, leaf));
                Self {
                    outer: constraints,
                    between: EntryBetween::Inline,
                    inner,
                    density,
                    held: held.step(0, stop),
                }
            }
            CoordinatorNodes::TwoDirect(pair) => {
                let (k0, w0) = pair.unpack(0);
                let (mid, stop0) = enter_link(k0, &w0, constraints, density, (nodes, 1, leaf));
                let held = held.step(0, stop0);
                let (k1, w1) = pair.unpack(1);
                let (inner, stop1) = enter_link(k1, &w1, mid, density, (nodes, 2, leaf));
                Self {
                    outer: constraints,
                    between: EntryBetween::OneMid(mid),
                    inner,
                    density,
                    held: held.step(1, stop1),
                }
            }
            CoordinatorNodes::Many(slice) => {
                Self::through_many(nodes, slice, constraints, density, held, leaf)
            }
            _ => Self {
                outer: constraints,
                between: EntryBetween::Inline,
                inner: constraints,
                density,
                held,
            },
        }
    }

    fn through_many(
        nodes: &CoordinatorNodes,
        slice: &[super::coordinator_node::CoordinatorNode],
        constraints: Constraints,
        density: f32,
        mut held: HeldLinks,
        leaf: DirectIntrinsicLeaf<'_>,
    ) -> Self {
        let mut between: SmallVec<[Constraints; 3]> = SmallVec::new();
        let mut inner = constraints;
        for (index, node) in slice.iter().enumerate() {
            if index > 0 {
                between.push(inner);
            }
            if let Source::Direct { kind, words, .. } = &node.source {
                let (next, stop) =
                    enter_link(*kind, words, inner, density, (nodes, index + 1, leaf));
                inner = next;
                held = held.step(index, stop);
            }
        }
        Self {
            outer: constraints,
            between: EntryBetween::Many(between),
            inner,
            density,
            held,
        }
    }

    #[inline]
    pub(super) fn asks_policy_hold(&self) -> AskHold {
        self.held.asks_policy()
    }

    #[inline]
    pub(super) fn is_alone(&self) -> bool {
        self.held.is_alone()
    }

    #[inline]
    fn mid(&self) -> &Constraints {
        match &self.between {
            EntryBetween::OneMid(mid) => mid,
            _ => &self.outer,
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
    #[inline]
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
        let inner = &entry.inner;
        let density = entry.density;
        match nodes {
            CoordinatorNodes::OneDirect { kind, words, .. } => {
                self.leave_link(
                    (*kind, words),
                    (&entry.outer, inner),
                    (entry.held.asks(0), density),
                );
            }
            CoordinatorNodes::TwoDirect(pair) => {
                let mid = entry.mid();
                let (k1, w1) = pair.unpack(1);
                self.leave_link((k1, &w1), (mid, inner), (entry.held.asks(1), density));
                self.moved |= pair.inner_measured_size().replace(self.size) != self.size;
                let (k0, w0) = pair.unpack(0);
                self.leave_link(
                    (k0, &w0),
                    (&entry.outer, mid),
                    (entry.held.asks(0), density),
                );
            }
            CoordinatorNodes::Many(slice) => self.leave_many(slice, entry),
            _ => {}
        }
    }

    fn leave_many(
        &mut self,
        slice: &[super::coordinator_node::CoordinatorNode],
        entry: &DirectEntry,
    ) {
        let EntryBetween::Many(between) = &entry.between else {
            return;
        };
        let mut inner = &entry.inner;
        let density = entry.density;
        for (index, node) in slice.iter().enumerate().rev() {
            let outer = index
                .checked_sub(1)
                .and_then(|i| between.get(i))
                .unwrap_or(&entry.outer);
            if let Source::Direct { kind, words, .. } = &node.source {
                self.leave_link(
                    (*kind, words),
                    (outer, inner),
                    (entry.held.asks(index), density),
                );
            }
            if index > 0 {
                self.moved |= node.measured_size.replace(self.size) != self.size;
            }
            let offset = self.content_offset;
            self.moved |= node.accumulated_offset.replace(offset) != offset;
            inner = outer;
        }
    }

    // Lets the measure out through one link, given `outer` and giving `inner`
    // to its content. `asked`: whether the hold of the link is read.
    #[inline]
    fn leave_link(
        &mut self,
        (kind, words): (DirectLayoutKind, &Words),
        (outer, inner): (&Constraints, &Constraints),
        (asked, density): (AskHold, f32),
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
            DirectLayoutKind::IntrinsicSize => {
                if asked == AskHold::Compute {
                    self.hold = None;
                }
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
        (asked, density): (AskHold, f32),
    ) {
        if asked == AskHold::Compute {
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
