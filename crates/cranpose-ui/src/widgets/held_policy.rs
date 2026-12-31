//! The measure policy a layout node holds, shared between nodes where its
//! value allows.

use std::{any::Any, cell::RefCell, rc::Rc};

use cranpose_ui_layout::MeasurePolicy;

use crate::{
    layout::{
        AnsweredSizes,
        policies::{
            BoxMeasurePolicy, EmptyMeasurePolicy, FlexMeasurePolicy, FlowMeasurePolicy,
            LeafMeasurePolicy,
        },
    },
    widgets::image::ImageMeasurePolicy,
};

// How many recent policies of one kind [`held_policy`] keeps to share.
const SHARED_POLICIES: usize = 8;

struct RecentPolicyCache {
    slots: [Option<Rc<PolicySlot>>; SHARED_POLICIES],
}

impl RecentPolicyCache {
    const fn new() -> Self {
        Self {
            slots: [const { None }; SHARED_POLICIES],
        }
    }

    // Checks the top two most-used slots without taking a mutable borrow or
    // rewriting slot order, keeping hot repeated or alternating pairs
    // write-free in L1.
    #[inline]
    fn find_top(&self, matches: impl Fn(&PolicySlot) -> bool) -> Option<Rc<PolicySlot>> {
        if let Some(first) = &self.slots[0]
            && matches(first)
        {
            return Some(Rc::clone(first));
        }
        if let Some(second) = &self.slots[1]
            && matches(second)
        {
            return Some(Rc::clone(second));
        }
        None
    }

    #[cold]
    #[inline(never)]
    fn find_or_insert(
        &mut self,
        matches: &dyn Fn(&PolicySlot) -> bool,
        make: &mut dyn FnMut() -> PolicySlot,
    ) -> Rc<PolicySlot> {
        for index in 0..SHARED_POLICIES {
            let Some(slot) = &self.slots[index] else {
                break;
            };
            if matches(slot) {
                if index > 1 {
                    self.slots.swap(index, index - 1);
                    return Rc::clone(
                        self.slots[index - 1]
                            .as_ref()
                            .expect("matched policy slot is occupied"),
                    );
                }
                return Rc::clone(slot);
            }
        }
        let slot = Rc::new(make());
        self.slots[SHARED_POLICIES - 1] = None;
        self.slots.rotate_right(1);
        self.slots[0] = Some(Rc::clone(&slot));
        slot
    }
}

static EMPTY_MEASURE_POLICY: EmptyMeasurePolicy = EmptyMeasurePolicy;

pub(crate) enum PolicySlot {
    Box(BoxMeasurePolicy),
    Flex(FlexMeasurePolicy),
    Flow(FlowMeasurePolicy),
    Leaf(LeafMeasurePolicy),
    Image(ImageMeasurePolicy),
    Custom(Rc<dyn MeasurePolicy>),
}

// A node's measure policy in one word (`Option<Rc<PolicySlot>>`): `None` is
// `EmptyMeasurePolicy` with no allocation or refcount traffic, built-in flex
// and box policies share an interned `Rc<PolicySlot>`, and custom policies
// wrap `Rc<dyn MeasurePolicy>`.
#[derive(Clone, Default)]
pub(crate) struct StoredMeasurePolicy(Option<Rc<PolicySlot>>);

const _: () = assert!(
    size_of::<StoredMeasurePolicy>() == size_of::<usize>(),
    "StoredMeasurePolicy stays one word"
);

impl StoredMeasurePolicy {
    #[inline]
    pub(crate) const fn empty() -> Self {
        Self(None)
    }

    #[inline]
    pub(crate) const fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    #[inline]
    pub(crate) fn is_zero_when_childless(&self) -> bool {
        matches!(
            self.0.as_deref(),
            None | Some(PolicySlot::Box(_) | PolicySlot::Flex(_))
        )
    }

    #[inline]
    pub(crate) fn as_flex(&self) -> Option<&FlexMeasurePolicy> {
        match self.0.as_deref() {
            Some(PolicySlot::Flex(policy)) => Some(policy),
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn as_dyn(&self) -> &dyn MeasurePolicy {
        match &self.0 {
            None => &EMPTY_MEASURE_POLICY,
            Some(slot) => match &**slot {
                PolicySlot::Box(policy) => policy,
                PolicySlot::Flex(policy) => policy,
                PolicySlot::Flow(policy) => policy,
                PolicySlot::Leaf(policy) => policy,
                PolicySlot::Image(policy) => policy,
                PolicySlot::Custom(policy) => &**policy,
            },
        }
    }

    // The policies of this crate answer sizes that keep the constraints.
    #[inline]
    pub(crate) fn answered_sizes(&self) -> AnsweredSizes {
        match self.0.as_deref() {
            Some(PolicySlot::Custom(_)) => AnsweredSizes::MayBreakThem,
            _ => AnsweredSizes::KeepConstraints,
        }
    }

    // Only tight non-RTL boxes and custom policies can ignore child sizes.
    pub(crate) fn may_ignore_child_sizes(
        &self,
        constraints: cranpose_ui_layout::Constraints,
    ) -> bool {
        match self.0.as_deref() {
            Some(PolicySlot::Box(policy)) => {
                constraints.is_tight() && !policy.layout_direction.is_rtl()
            }
            Some(PolicySlot::Custom(_)) => true,
            _ => false,
        }
    }

    pub(crate) fn from_rc(policy: Rc<dyn MeasurePolicy>) -> Self {
        try_shared_policy(&*policy)
            .unwrap_or_else(|| Self(Some(Rc::new(PolicySlot::Custom(policy)))))
    }

    #[inline]
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                Rc::ptr_eq(a, b)
                    || matches!(
                        (&**a, &**b),
                        (PolicySlot::Custom(ca), PolicySlot::Custom(cb)) if Rc::ptr_eq(ca, cb)
                    )
            }
            _ => false,
        }
    }
}

// The policies of rows, columns and boxes recently made on a thread, which
// later nodes with an equal one share.
pub(crate) struct RecentPolicies {
    flex_horizontal: RefCell<RecentPolicyCache>,
    flex_vertical: RefCell<RecentPolicyCache>,
    boxes: RefCell<RecentPolicyCache>,
    flow: RefCell<RecentPolicyCache>,
    leaf: RefCell<RecentPolicyCache>,
    image: RefCell<RecentPolicyCache>,
}

impl RecentPolicies {
    pub(crate) const fn new() -> Self {
        Self {
            flex_horizontal: RefCell::new(RecentPolicyCache::new()),
            flex_vertical: RefCell::new(RecentPolicyCache::new()),
            boxes: RefCell::new(RecentPolicyCache::new()),
            flow: RefCell::new(RecentPolicyCache::new()),
            leaf: RefCell::new(RecentPolicyCache::new()),
            image: RefCell::new(RecentPolicyCache::new()),
        }
    }
}

// `policy` as a node holds it. Every leaf uses the zero-cost `None` empty
// policy. A row's, a column's or a box's policy, plain values all, is
// shared with the nodes recently made with an equal one: a screen of rows
// and boxes in a few arrangements keeps a few policies, not one a node. Any
// other policy, which may hold what its node's caller gave it, gets an
// allocation of its own and goes with its nodes.
#[inline]
fn try_shared_policy(any: &dyn Any) -> Option<StoredMeasurePolicy> {
    if any.is::<EmptyMeasurePolicy>() {
        return Some(StoredMeasurePolicy::empty());
    }
    if let Some(flex) = any.downcast_ref::<FlexMeasurePolicy>() {
        return Some(shared_flex(flex));
    }
    if let Some(boxed) = any.downcast_ref::<BoxMeasurePolicy>() {
        return Some(shared_box(boxed));
    }
    if let Some(flow) = any.downcast_ref::<FlowMeasurePolicy>() {
        return Some(shared_flow(flow));
    }
    if let Some(leaf) = any.downcast_ref::<LeafMeasurePolicy>() {
        return Some(shared_leaf(leaf));
    }
    if let Some(image) = any.downcast_ref::<ImageMeasurePolicy>() {
        return Some(shared_image(image));
    }
    None
}

#[cold]
#[inline(never)]
fn custom_policy<P: MeasurePolicy + Clone>(policy: &P) -> StoredMeasurePolicy {
    StoredMeasurePolicy(Some(Rc::new(PolicySlot::Custom(Rc::new(policy.clone())))))
}

pub(crate) fn held_policy<P: MeasurePolicy + Clone>(policy: &P) -> StoredMeasurePolicy {
    try_shared_policy(policy).unwrap_or_else(|| custom_policy(policy))
}

// Each crate that composes a row, a column or a box instantiates
// `held_policy` for its policy. These read the thread's state in this crate
// alone: read from `held_policy`, the state's initializer took a copy in each
// such crate, 5 KB of code on an ESP32.
#[cold]
#[inline(never)]
fn share_recent_slow(
    recent: &RefCell<RecentPolicyCache>,
    matches: &dyn Fn(&PolicySlot) -> bool,
    make: &mut dyn FnMut() -> PolicySlot,
) -> StoredMeasurePolicy {
    StoredMeasurePolicy(Some(recent.borrow_mut().find_or_insert(matches, make)))
}

#[inline(never)]
fn shared_flex(policy: &FlexMeasurePolicy) -> StoredMeasurePolicy {
    if let Some(Some(kept)) = crate::thread_state::try_with(|state| {
        let recent = match policy.axis {
            cranpose_ui_layout::Axis::Horizontal => &state.recent_policies.flex_horizontal,
            cranpose_ui_layout::Axis::Vertical => &state.recent_policies.flex_vertical,
        };
        recent
            .borrow()
            .find_top(|slot| matches!(slot, PolicySlot::Flex(f) if f == policy))
    }) {
        return StoredMeasurePolicy(Some(kept));
    }
    shared_flex_slow(policy)
}

#[cold]
#[inline(never)]
fn shared_flex_slow(policy: &FlexMeasurePolicy) -> StoredMeasurePolicy {
    crate::thread_state::with(|state| {
        let recent = match policy.axis {
            cranpose_ui_layout::Axis::Horizontal => &state.recent_policies.flex_horizontal,
            cranpose_ui_layout::Axis::Vertical => &state.recent_policies.flex_vertical,
        };
        share_recent_slow(
            recent,
            &|slot| matches!(slot, PolicySlot::Flex(f) if f == policy),
            &mut || PolicySlot::Flex(policy.clone()),
        )
    })
}

#[inline(never)]
fn shared_box(policy: &BoxMeasurePolicy) -> StoredMeasurePolicy {
    if let Some(Some(kept)) = crate::thread_state::try_with(|state| {
        state
            .recent_policies
            .boxes
            .borrow()
            .find_top(|slot| matches!(slot, PolicySlot::Box(b) if b == policy))
    }) {
        return StoredMeasurePolicy(Some(kept));
    }
    shared_box_slow(policy)
}

#[cold]
#[inline(never)]
fn shared_box_slow(policy: &BoxMeasurePolicy) -> StoredMeasurePolicy {
    crate::thread_state::with(|state| {
        share_recent_slow(
            &state.recent_policies.boxes,
            &|slot| matches!(slot, PolicySlot::Box(b) if b == policy),
            &mut || PolicySlot::Box(policy.clone()),
        )
    })
}

#[inline(never)]
fn shared_flow(policy: &FlowMeasurePolicy) -> StoredMeasurePolicy {
    crate::thread_state::with(|state| {
        share_recent_slow(
            &state.recent_policies.flow,
            &|slot| matches!(slot, PolicySlot::Flow(f) if f == policy),
            &mut || PolicySlot::Flow(policy.clone()),
        )
    })
}

#[inline(never)]
fn shared_leaf(policy: &LeafMeasurePolicy) -> StoredMeasurePolicy {
    crate::thread_state::with(|state| {
        share_recent_slow(
            &state.recent_policies.leaf,
            &|slot| matches!(slot, PolicySlot::Leaf(l) if l == policy),
            &mut || PolicySlot::Leaf(policy.clone()),
        )
    })
}

#[inline(never)]
fn shared_image(policy: &ImageMeasurePolicy) -> StoredMeasurePolicy {
    crate::thread_state::with(|state| {
        share_recent_slow(
            &state.recent_policies.image,
            &|slot| matches!(slot, PolicySlot::Image(i) if i == policy),
            &mut || PolicySlot::Image(policy.clone()),
        )
    })
}
