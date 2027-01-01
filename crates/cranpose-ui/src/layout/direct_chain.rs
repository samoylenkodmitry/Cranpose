//! The measure of a chain whose layout modifiers are all plain elements that
//! this module knows: constraints on the way in, then size, content offset,
//! alignment lines and hold on the way out, each link once a way.

use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_foundation::{PLAIN_WORDS_MAX, PlainElement, PlainLayout};
use cranpose_ui_graphics::float::{at_least, within};
use cranpose_ui_layout::{
    AlignmentLines, Constraints, HeldIntrinsic, Measurables, MeasurePolicy, WrappedHold,
};
use smallvec::SmallVec;

use super::{
    LayoutBuilderState, ModifierChainInputs,
    apparent_size::Centered,
    coordinator_chain::CoordinatorChain,
    coordinator_node::{CoordinatorNodes, DirectLayoutKind, Source},
    layout_child_measurable::ChildMeasurableList,
    layout_child_measure_state::{ChildPass, ChildStates, ReadIntrinsicsCarry},
};
use crate::{
    modifier::{Point, Size},
    modifier_nodes::{
        FillElement, FractionalOffsetElement, IntrinsicSizeElement, OffsetElement, PaddingElement,
        SizeElement,
    },
    widgets::nodes::{IntrinsicKind, MeasuredHold, NodeCache},
};

type Words = [u32; PLAIN_WORDS_MAX];

// Whether a link or policy is asked for its measurement hold.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AskHold {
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
    Outer(u16),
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
            Self::Outer(links) => index < usize::from(links),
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
}

// The leaf beneath a direct chain when an `IntrinsicSize` modifier or an
// intrinsic pass queries it.
#[derive(Clone, Copy)]
pub(super) enum DirectIntrinsicLeaf<'a> {
    Policy {
        node_id: NodeId,
        policy: &'a dyn MeasurePolicy,
        child_states: &'a ChildStates<'a>,
        chain_inputs: &'a ModifierChainInputs,
        cache: &'a NodeCache,
        pass: &'a Rc<LayoutBuilderState>,
    },
    Zero,
}

#[derive(Clone, Copy)]
pub(super) enum ResolvedIntrinsicLeaf<'a> {
    Policy {
        policy: &'a dyn MeasurePolicy,
        measurables: Measurables<'a>,
    },
    Zero,
}

impl ResolvedIntrinsicLeaf<'_> {
    #[inline]
    pub(super) fn intrinsic_range(self, kind: IntrinsicKind) -> HeldIntrinsic {
        match self {
            Self::Policy {
                policy,
                measurables,
            } => policy.intrinsic_range(measurables, kind),
            Self::Zero => HeldIntrinsic::any(0.0),
        }
    }
}

#[cold]
#[inline(never)]
fn enter_intrinsic_link(
    words: &Words,
    outer: Constraints,
    (chain, next_index, leaf): (&CoordinatorChain, usize, &DirectIntrinsicLeaf<'_>),
    carry: &mut ReadIntrinsicsCarry,
) -> Constraints {
    IntrinsicSizeElement::from_words(words).inner_constraints(outer, &mut |kind| match *leaf {
        DirectIntrinsicLeaf::Policy {
            node_id,
            policy,
            child_states,
            chain_inputs,
            cache,
            pass,
        } => {
            let _reading = pass.context.measure_reads.reading(node_id);
            let clean = !cache.has_any_dirt();
            if clean && let Some(hit) = cache.inner_intrinsic_range(next_index, kind) {
                *carry = ReadIntrinsicsCarry::KeepPrevious;
                return hit.size;
            }
            let child_list = ChildMeasurableList::new(*child_states, pass, ChildPass::Measure);
            let measurables = child_list.measurables(chain_inputs);
            let resolved = ResolvedIntrinsicLeaf::Policy {
                policy,
                measurables,
            };
            let seen = pass.context.measure_reads.seen();
            let held = chain.intrinsic_range_from_index(next_index, &resolved, kind);
            if clean && !pass.child_error.is_set() && pass.context.measure_reads.seen() == seen {
                cache.store_inner_intrinsic_range(next_index, kind, held);
            }
            held.size
        }
        DirectIntrinsicLeaf::Zero => {
            chain
                .intrinsic_range_from_index(next_index, &ResolvedIntrinsicLeaf::Zero, kind)
                .size
        }
    })
}

#[derive(Clone, Copy)]
pub(super) struct FixedSizePaddingEntry {
    pub(super) target: Size,
    pub(super) between: Size,
    pub(super) padding: f32,
    pub(super) inner: Constraints,
}

impl FixedSizePaddingEntry {
    #[inline]
    pub(super) fn try_enter(
        pair: &super::coordinator_node::DirectPair,
        constraints: Constraints,
    ) -> Option<Self> {
        let (target, padding) = pair.fixed_size_and_uniform_padding()?;
        if !(constraints.min_width <= constraints.max_width
            && constraints.min_height <= constraints.max_height
            && padding >= 0.0
            && padding.is_finite())
        {
            return None;
        }
        let width = within(target.width, constraints.min_width, constraints.max_width);
        let height = within(
            target.height,
            constraints.min_height,
            constraints.max_height,
        );
        let pad2 = padding + padding;
        let inner_w = at_least(width - pad2, 0.0);
        let inner_h = at_least(height - pad2, 0.0);
        Some(Self {
            target,
            between: Size { width, height },
            padding,
            inner: Constraints {
                min_width: inner_w,
                max_width: inner_w,
                min_height: inner_h,
                max_height: inner_h,
            },
        })
    }

    #[inline]
    pub(super) fn leave(
        self,
        pair: &super::coordinator_node::DirectPair,
        inner_size: Size,
        ask_hold: AskHold,
        out_hold: &mut MeasuredHold,
    ) -> (Size, bool) {
        let pad_size = if inner_size.width.is_nan() || inner_size.height.is_nan() {
            let pad2 = self.padding + self.padding;
            let tight = Constraints::tight(self.between.width, self.between.height);
            let (width, height) =
                tight.constrain(inner_size.width + pad2, inner_size.height + pad2);
            Size { width, height }
        } else {
            self.between
        };
        let moved = pair.inner_measured_size().replace(pad_size) != pad_size;
        let width = if f32::eq(&self.target.width, &self.between.width) {
            self.target.width
        } else {
            pad_size.width
        };
        let height = if f32::eq(&self.target.height, &self.between.height) {
            self.target.height
        } else {
            pad_size.height
        };
        let outer_size = Size { width, height };
        if ask_hold == AskHold::Compute {
            *out_hold = if outer_size == self.target {
                MeasuredHold::SizedAlone
            } else {
                MeasuredHold::None
            };
        }
        (outer_size, moved)
    }
}

enum DirectLinks {
    One,
    FixedSizePadding(FixedSizePaddingEntry),
    Two(Constraints),
    // What each link inside the outermost one was given.
    Many(SmallVec<[Constraints; 3]>),
}

const _: () = assert!(size_of::<DirectLinks>() <= 64, "DirectLinks stays compact");

// The constraints of a direct chain, from the node's own to the ones of its
// measure policy.
pub(super) struct DirectEntry {
    outer: Constraints,
    links: DirectLinks,
    pub(super) inner: Constraints,
    density: f32,
    held: HeldLinks,
    read_intrinsics_carry: ReadIntrinsicsCarry,
}

impl DirectEntry {
    pub(super) fn through(
        chain: &CoordinatorChain,
        constraints: Constraints,
        density: f32,
        held: HeldLinks,
        leaf: &DirectIntrinsicLeaf<'_>,
    ) -> Self {
        let mut entry = Self {
            outer: constraints,
            links: DirectLinks::One,
            inner: constraints,
            density,
            held,
            read_intrinsics_carry: ReadIntrinsicsCarry::Fresh,
        };
        match chain.nodes() {
            CoordinatorNodes::OneDirect { kind, words, .. } => {
                entry.enter(0, *kind, words, chain, leaf);
            }
            CoordinatorNodes::TwoDirect(pair) => {
                if let Some(fsp) = FixedSizePaddingEntry::try_enter(pair, constraints) {
                    entry.inner = fsp.inner;
                    if entry.held == HeldLinks::AllAndPolicy {
                        entry.held = HeldLinks::Outer(1);
                    }
                    entry.links = DirectLinks::FixedSizePadding(fsp);
                    return entry;
                }
                let (k0, w0) = pair.unpack(0);
                entry.enter(0, k0, &w0, chain, leaf);
                let between = entry.inner;
                let (k1, w1) = pair.unpack(1);
                entry.enter(1, k1, &w1, chain, leaf);
                entry.links = DirectLinks::Two(between);
            }
            CoordinatorNodes::Many(slice) => {
                entry.enter_many(slice, chain, leaf);
            }
            _ => {}
        }
        entry
    }

    #[cold]
    #[inline(never)]
    fn enter_many(
        &mut self,
        slice: &[super::coordinator_node::CoordinatorNode],
        chain: &CoordinatorChain,
        leaf: &DirectIntrinsicLeaf<'_>,
    ) {
        let mut between = SmallVec::new();
        for (index, node) in slice.iter().enumerate() {
            if index > 0 {
                between.push(self.inner);
            }
            if let Source::Direct { kind, words, .. } = &node.source {
                self.enter(index, *kind, words, chain, leaf);
            }
        }
        self.links = DirectLinks::Many(between);
    }

    #[inline]
    fn enter(
        &mut self,
        index: usize,
        kind: DirectLayoutKind,
        words: &Words,
        chain: &CoordinatorChain,
        leaf: &DirectIntrinsicLeaf<'_>,
    ) {
        let outer = self.inner;
        let stop = match kind {
            DirectLayoutKind::Padding => {
                self.inner = PaddingElement::from_words(words).inner_constraints_prepared(outer);
                HoldStop::PassThrough
            }
            DirectLayoutKind::Fill => {
                let fill = FillElement::from_words(words);
                self.inner = fill.inner_constraints(outer, self.density);
                if fill.holds_alone(outer) {
                    HoldStop::HoldsAlone
                } else {
                    HoldStop::PassThrough
                }
            }
            DirectLayoutKind::Size => {
                let size = SizeElement::from_words(words);
                self.inner = size.inner_constraints_prepared(outer);
                if size.holds_alone() {
                    HoldStop::HoldsAlone
                } else {
                    HoldStop::PassThrough
                }
            }
            DirectLayoutKind::IntrinsicSize => {
                self.inner = enter_intrinsic_link(
                    words,
                    outer,
                    (chain, index + 1, leaf),
                    &mut self.read_intrinsics_carry,
                );
                HoldStop::NoHold
            }
            DirectLayoutKind::Offset
            | DirectLayoutKind::FractionalOffset
            | DirectLayoutKind::PassThrough
            | DirectLayoutKind::Unsupported => HoldStop::PassThrough,
        };
        if stop != HoldStop::PassThrough && self.held == HeldLinks::AllAndPolicy {
            self.held = match stop {
                HoldStop::HoldsAlone => {
                    u16::try_from(index + 1).map_or(HeldLinks::None, HeldLinks::Outer)
                }
                HoldStop::NoHold => HeldLinks::None,
                HoldStop::PassThrough => unreachable!("checked above"),
            };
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
    pub(super) fn read_intrinsics_carry(&self) -> ReadIntrinsicsCarry {
        self.read_intrinsics_carry
    }
}

// What the measure policy measured inside a direct chain and, once the links
// have let it out, what the chain measured.
pub(super) struct DirectMeasure<'a> {
    pub(super) size: Size,
    // Where the content of the innermost link left so far stands.
    pub(super) content_offset: Point,
    pub(super) alignment_lines: AlignmentLines,
    pub(super) hold: &'a mut MeasuredHold,
    // Whether a link inside the outermost one got another size or offset.
    pub(super) moved: bool,
}

impl<'a> DirectMeasure<'a> {
    #[inline]
    pub(super) fn of_policy(
        size: Size,
        alignment_lines: AlignmentLines,
        hold: &'a mut MeasuredHold,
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
            CoordinatorNodes::TwoDirect(pair) => match &entry.links {
                DirectLinks::FixedSizePadding(fsp) => {
                    self.move_content(Point {
                        x: fsp.padding,
                        y: fsp.padding,
                    });
                    let (outer_size, moved) =
                        fsp.leave(pair, self.size, entry.held.asks(0), self.hold);
                    self.moved |= moved;
                    self.size = outer_size;
                }
                DirectLinks::Two(between) => {
                    let (k1, w1) = pair.unpack(1);
                    self.leave_link((k1, &w1), (between, inner), (entry.held.asks(1), density));
                    self.moved |= pair.inner_measured_size().replace(self.size) != self.size;
                    let (k0, w0) = pair.unpack(0);
                    self.leave_link(
                        (k0, &w0),
                        (&entry.outer, between),
                        (entry.held.asks(0), density),
                    );
                }
                _ => {}
            },
            CoordinatorNodes::Many(slice) => self.leave_many(slice, entry),
            _ => {}
        }
    }

    fn leave_many(
        &mut self,
        slice: &[super::coordinator_node::CoordinatorNode],
        entry: &DirectEntry,
    ) {
        let between: &[Constraints] = match &entry.links {
            DirectLinks::Many(between) => between,
            _ => &[],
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
                self.wrap(&padding, (outer, inner), size, (asked, density), || false);
                self.move_content(offset);
            }
            DirectLayoutKind::Fill => {
                let fill = FillElement::from_words(words);
                let size = fill.place_size(*outer, *inner, self.size);
                self.wrap(&fill, (outer, inner), size, (asked, density), || {
                    fill.holds_alone(*outer)
                });
            }
            DirectLayoutKind::Size => {
                self.leave_size(words, (outer, inner), (asked, density));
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
                    *self.hold = MeasuredHold::None;
                }
            }
            DirectLayoutKind::PassThrough | DirectLayoutKind::Unsupported => {}
        }
    }

    #[inline]
    fn leave_size(
        &mut self,
        words: &Words,
        (outer, inner): (&Constraints, &Constraints),
        (asked, density): (AskHold, f32),
    ) {
        if let Some(target) = SizeElement::fixed_prepared_size(words) {
            let width = if target.width >= inner.min_width && target.width <= inner.max_width {
                target.width
            } else {
                self.size.width
            };
            let height = if target.height >= inner.min_height && target.height <= inner.max_height {
                target.height
            } else {
                self.size.height
            };
            let size = Size { width, height };
            if asked == AskHold::Compute {
                *self.hold = if size == target {
                    MeasuredHold::SizedAlone
                } else {
                    MeasuredHold::None
                };
            }
            self.size = size;
            return;
        }
        let element = SizeElement::from_words(words);
        let size = element.place_size_prepared(*inner, self.size);
        self.wrap(&element, (outer, inner), size, (asked, density), || {
            element.holds_alone()
        });
    }

    #[inline]
    fn wrap(
        &mut self,
        element: &impl PlainLayout,
        (outer, inner): (&Constraints, &Constraints),
        size: Size,
        (asked, density): (AskHold, f32),
        holds_alone: impl FnOnce() -> bool,
    ) {
        if asked == AskHold::Compute {
            let wrapped = WrappedHold {
                size: self.size,
                hold: self.hold.to_constraints_hold(*inner, self.size),
            };
            if !self.hold.is_some() && !holds_alone() {
                debug_assert!(
                    element
                        .measure_hold(density, *outer, size, wrapped)
                        .is_none(),
                    "direct chain link skipped a non-None measure_hold"
                );
            } else {
                *self.hold =
                    MeasuredHold::from_option(element.measure_hold(density, *outer, size, wrapped));
            }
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
