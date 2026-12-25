//! The measure policy a layout node holds, compactly encoded in 4 bytes and
//! shared between nodes where its value allows.

use std::{
    any::Any,
    cell::{Cell, RefCell},
    marker::PhantomData,
    rc::Rc,
};

use cranpose_ui_layout::{Axis, HorizontalAlignment, MeasurePolicy, VerticalAlignment};

use crate::{
    LayoutDirection,
    layout::{
        AnsweredSizes,
        core::{Alignment, LinearArrangement},
        policies::{
            BoxMeasurePolicy, CrossAxisAlignment, EmptyMeasurePolicy, FlexMeasurePolicy,
            FlowMeasurePolicy, LeafMeasurePolicy,
        },
    },
    modifier::Size,
    widgets::image::ImageMeasurePolicy,
};

// Top 2 bits select the 4-byte representation:
// - `00`: direct static table index `0..46` (`Empty`, zero `Leaf`, all 36
//         `Box`, and 8 default 1x/2x `Row`/`Column` policies; zero TLS/drop)
// - `10`: append-only thread pool index `0..64` in `!needs_drop`
//         `ThreadCells::flex_pool` for non-default `FlexMeasurePolicy` values
// - `11`: refcounted `PolicyTable` entry (`CUSTOM_BIT` distinguishes custom `Rc`)
const TAG_MASK: u32 = 0b11 << 30;
const FLEX_POOL_TAG: u32 = 0b10 << 30;
const TABLE_TAG: u32 = 0b11 << 30;
const CUSTOM_BIT: u32 = 1 << 29;
const TABLE_INDEX_MASK: u32 = (1 << 29) - 1;

const EMPTY_ID: u32 = 0;
const LEAF_ZERO_ID: u32 = 1;
const BOX_ID_BASE: u32 = 2;
const STATIC_FLEX_ID_BASE: u32 = BOX_ID_BASE + 36;

const RECENT_BUILTINS: usize = 8;

static EMPTY_MEASURE_POLICY: EmptyMeasurePolicy = EmptyMeasurePolicy;
static LEAF_ZERO_POLICY: LeafMeasurePolicy = LeafMeasurePolicy {
    intrinsic_size: Size {
        width: 0.0,
        height: 0.0,
    },
};

const fn make_box_policy(index: usize) -> BoxMeasurePolicy {
    let horizontal = match index % 3 {
        0 => HorizontalAlignment::Start,
        1 => HorizontalAlignment::CenterHorizontally,
        _ => HorizontalAlignment::End,
    };
    let vertical = match (index / 3) % 3 {
        0 => VerticalAlignment::Top,
        1 => VerticalAlignment::CenterVertically,
        _ => VerticalAlignment::Bottom,
    };
    let propagate_min_constraints = ((index / 9) & 1) != 0;
    let layout_direction = if (index / 18) == 0 {
        LayoutDirection::Ltr
    } else {
        LayoutDirection::Rtl
    };
    BoxMeasurePolicy {
        content_alignment: Alignment::new(horizontal, vertical),
        propagate_min_constraints,
        layout_direction,
    }
}

const fn build_box_policies() -> [BoxMeasurePolicy; 36] {
    let mut table = [const { make_box_policy(0) }; 36];
    let mut i = 1;
    while i < 36 {
        table[i] = make_box_policy(i);
        i += 1;
    }
    table
}

const fn make_static_flex_policy(index: usize) -> FlexMeasurePolicy {
    let cross_axis_alignment = if (index & 1) == 0 {
        CrossAxisAlignment::Start
    } else {
        CrossAxisAlignment::Center
    };
    let axis = if ((index >> 1) & 1) == 0 {
        Axis::Horizontal
    } else {
        Axis::Vertical
    };
    let density = if ((index >> 2) & 1) == 0 { 1.0 } else { 2.0 };
    FlexMeasurePolicy {
        axis,
        main_axis_arrangement: LinearArrangement::Start,
        cross_axis_alignment,
        density,
        layout_direction: LayoutDirection::Ltr,
    }
}

const fn build_static_flex_policies() -> [FlexMeasurePolicy; 8] {
    let mut table = [const { make_static_flex_policy(0) }; 8];
    let mut i = 1;
    while i < 8 {
        table[i] = make_static_flex_policy(i);
        i += 1;
    }
    table
}

static BOX_POLICIES: [BoxMeasurePolicy; 36] = build_box_policies();
static STATIC_FLEX_POLICIES: [FlexMeasurePolicy; 8] = build_static_flex_policies();

// 64-entry table indexed by `id & 63` so static resolution emits zero bounds check.
static STATIC_POLICIES: [&'static (dyn MeasurePolicy + Sync); 64] = {
    let mut table: [&'static (dyn MeasurePolicy + Sync); 64] = [&EMPTY_MEASURE_POLICY; 64];
    table[LEAF_ZERO_ID as usize] = &LEAF_ZERO_POLICY;
    let mut i = 0;
    while i < 36 {
        table[BOX_ID_BASE as usize + i] = &BOX_POLICIES[i];
        i += 1;
    }
    let mut j = 0;
    while j < 8 {
        table[STATIC_FLEX_ID_BASE as usize + j] = &STATIC_FLEX_POLICIES[j];
        j += 1;
    }
    table
};

#[inline]
const fn is_table_id(id: u32) -> bool {
    (id & TAG_MASK) == TABLE_TAG
}

#[inline]
const fn encode_box(policy: &BoxMeasurePolicy) -> u32 {
    let h = match policy.content_alignment.horizontal {
        HorizontalAlignment::Start => 0u32,
        HorizontalAlignment::CenterHorizontally => 1,
        HorizontalAlignment::End => 2,
    };
    let v = match policy.content_alignment.vertical {
        VerticalAlignment::Top => 0u32,
        VerticalAlignment::CenterVertically => 1,
        VerticalAlignment::Bottom => 2,
    };
    let prop = policy.propagate_min_constraints as u32;
    let dir = match policy.layout_direction {
        LayoutDirection::Ltr => 0u32,
        LayoutDirection::Rtl => 1,
    };
    BOX_ID_BASE + h + v * 3 + prop * 9 + dir * 18
}

#[inline]
fn encode_static_flex(policy: &FlexMeasurePolicy) -> Option<u32> {
    if policy.main_axis_arrangement != LinearArrangement::Start
        || policy.layout_direction != LayoutDirection::Ltr
    {
        return None;
    }
    let cross = match policy.cross_axis_alignment {
        CrossAxisAlignment::Start => 0u32,
        CrossAxisAlignment::Center => 1,
        CrossAxisAlignment::End => return None,
    };
    let density = match policy.density.to_bits() {
        b if b == 1.0_f32.to_bits() => 0u32,
        b if b == 2.0_f32.to_bits() => 1,
        _ => return None,
    };
    let axis = match policy.axis {
        Axis::Horizontal => 0u32,
        Axis::Vertical => 1,
    };
    Some(STATIC_FLEX_ID_BASE + density * 4 + axis * 2 + cross)
}

#[inline]
fn flex_is_finite(policy: &FlexMeasurePolicy) -> bool {
    if !policy.density.is_finite() {
        return false;
    }
    match policy.main_axis_arrangement {
        LinearArrangement::SpacedBy(spacing) => spacing.is_finite(),
        LinearArrangement::SpacedByAligned { spacing, bias } => {
            spacing.is_finite() && bias.is_finite()
        }
        _ => true,
    }
}

#[inline]
fn encode_flex_pool(policy: &FlexMeasurePolicy) -> Option<u32> {
    if let Some(static_id) = encode_static_flex(policy) {
        return Some(static_id);
    }
    if !flex_is_finite(policy) {
        return None;
    }
    crate::thread_state::cells(|cells| {
        let len = cells.flex_pool_len.get();
        if len > 0 {
            let last = cells.flex_pool_last.get() & 63;
            if cells.flex_pool[usize::from(last)].get() == *policy {
                return Some(FLEX_POOL_TAG | u32::from(last));
            }
        }
        encode_flex_pool_scan(cells, policy, len)
    })
}

#[inline(never)]
fn encode_flex_pool_scan(
    cells: &crate::thread_state::ThreadCells,
    policy: &FlexMeasurePolicy,
    len: u8,
) -> Option<u32> {
    for (idx, slot) in (0..len).zip(cells.flex_pool.iter()) {
        if slot.get() == *policy {
            cells.flex_pool_last.set(idx);
            return Some(FLEX_POOL_TAG | u32::from(idx));
        }
    }
    let idx = usize::from(len);
    if idx < cells.flex_pool.len() {
        cells.flex_pool[idx].set(*policy);
        cells.flex_pool_len.set(len + 1);
        cells.flex_pool_last.set(len);
        return Some(FLEX_POOL_TAG | u32::from(len));
    }
    None
}

#[derive(Clone, PartialEq)]
pub(crate) enum BuiltinPolicy {
    Flex(FlexMeasurePolicy),
    Flow(FlowMeasurePolicy),
    Leaf(LeafMeasurePolicy),
    Image(ImageMeasurePolicy),
}

impl BuiltinPolicy {
    #[inline]
    fn as_dyn(&self) -> &dyn MeasurePolicy {
        match self {
            Self::Flex(policy) => policy,
            Self::Flow(policy) => policy,
            Self::Leaf(policy) => policy,
            Self::Image(policy) => policy,
        }
    }
}

// Stack storage backing a non-static policy for the duration of a measure or
// intrinsic query. Left untouched (`None`) on the fast static path.
#[derive(Default)]
pub(crate) enum PolicyBacking {
    #[default]
    None,
    Flex(FlexMeasurePolicy),
    Builtin(BuiltinPolicy),
    Custom(Rc<dyn MeasurePolicy>),
}

struct BuiltinEntry {
    refcount: u32,
    policy: BuiltinPolicy,
}

struct CustomEntry {
    refcount: u32,
    policy: Rc<dyn MeasurePolicy>,
}

#[derive(Default)]
struct PolicyTableInner {
    builtins: Vec<Option<BuiltinEntry>>,
    free_builtins: Vec<u32>,
    recent_builtins: [u32; RECENT_BUILTINS],
    customs: Vec<Option<CustomEntry>>,
    free_customs: Vec<u32>,
}

impl PolicyTableInner {
    const fn new() -> Self {
        Self {
            builtins: Vec::new(),
            free_builtins: Vec::new(),
            recent_builtins: [0; RECENT_BUILTINS],
            customs: Vec::new(),
            free_customs: Vec::new(),
        }
    }

    fn note_recent(&mut self, id: u32) {
        if self.recent_builtins[0] == id {
            return;
        }
        let pos = self
            .recent_builtins
            .iter()
            .position(|&kept| kept == id)
            .unwrap_or(RECENT_BUILTINS - 1);
        self.recent_builtins.copy_within(0..pos, 1);
        self.recent_builtins[0] = id;
    }

    fn intern_builtin(&mut self, policy: BuiltinPolicy) -> u32 {
        for &recent_id in &self.recent_builtins {
            if !is_table_id(recent_id) || (recent_id & CUSTOM_BIT) != 0 {
                continue;
            }
            let idx = (recent_id & TABLE_INDEX_MASK) as usize;
            if let Some(entry) = self.builtins.get_mut(idx).and_then(Option::as_mut)
                && entry.policy == policy
            {
                entry.refcount = entry
                    .refcount
                    .checked_add(1)
                    .expect("policy refcount overflow");
                self.note_recent(recent_id);
                return recent_id;
            }
        }
        for (idx, slot) in (0u32..).zip(self.builtins.iter_mut()) {
            if let Some(entry) = slot
                && entry.policy == policy
            {
                entry.refcount = entry
                    .refcount
                    .checked_add(1)
                    .expect("policy refcount overflow");
                let id = TABLE_TAG | idx;
                self.note_recent(id);
                return id;
            }
        }
        let entry = BuiltinEntry {
            refcount: 1,
            policy,
        };
        let idx = if let Some(free) = self.free_builtins.pop() {
            self.builtins[free as usize] = Some(entry);
            free
        } else {
            let idx = u32::try_from(self.builtins.len()).expect("builtin policy table overflow");
            assert!(idx <= TABLE_INDEX_MASK, "builtin policy ID space exhausted");
            self.builtins.push(Some(entry));
            idx
        };
        let id = TABLE_TAG | idx;
        self.note_recent(id);
        id
    }

    fn insert_custom(&mut self, policy: Rc<dyn MeasurePolicy>) -> u32 {
        let entry = CustomEntry {
            refcount: 1,
            policy,
        };
        let idx = if let Some(free) = self.free_customs.pop() {
            self.customs[free as usize] = Some(entry);
            free
        } else {
            let idx = u32::try_from(self.customs.len()).expect("custom policy table overflow");
            assert!(idx <= TABLE_INDEX_MASK, "custom policy ID space exhausted");
            self.customs.push(Some(entry));
            idx
        };
        TABLE_TAG | CUSTOM_BIT | idx
    }

    fn retain(&mut self, id: u32) {
        let idx = (id & TABLE_INDEX_MASK) as usize;
        if (id & CUSTOM_BIT) != 0 {
            let entry = self.customs[idx]
                .as_mut()
                .expect("live custom policy entry");
            entry.refcount = entry
                .refcount
                .checked_add(1)
                .expect("custom policy refcount overflow");
        } else {
            let entry = self.builtins[idx]
                .as_mut()
                .expect("live builtin policy entry");
            entry.refcount = entry
                .refcount
                .checked_add(1)
                .expect("builtin policy refcount overflow");
        }
    }

    // Returns a dropped custom `Rc` so it drops outside the table borrow.
    fn release(&mut self, id: u32) -> Option<Rc<dyn MeasurePolicy>> {
        let raw_idx = id & TABLE_INDEX_MASK;
        let idx = raw_idx as usize;
        if (id & CUSTOM_BIT) != 0 {
            let entry = self.customs.get_mut(idx)?.as_mut()?;
            entry.refcount -= 1;
            if entry.refcount == 0 {
                let removed = self.customs[idx].take();
                self.free_customs.push(raw_idx);
                return removed.map(|entry| entry.policy);
            }
            return None;
        }
        let entry = self.builtins.get_mut(idx)?.as_mut()?;
        entry.refcount -= 1;
        if entry.refcount == 0 {
            self.builtins[idx] = None;
            self.free_builtins.push(raw_idx);
            for slot in &mut self.recent_builtins {
                if *slot == id {
                    *slot = 0;
                }
            }
        }
        None
    }

    fn resolve_backing(&self, id: u32) -> PolicyBacking {
        let idx = (id & TABLE_INDEX_MASK) as usize;
        if (id & CUSTOM_BIT) != 0 {
            let entry = self.customs[idx]
                .as_ref()
                .expect("live custom policy entry");
            PolicyBacking::Custom(Rc::clone(&entry.policy))
        } else {
            let entry = self.builtins[idx]
                .as_ref()
                .expect("live builtin policy entry");
            PolicyBacking::Builtin(entry.policy.clone())
        }
    }

    fn as_dyn_ref(&self, id: u32) -> &dyn MeasurePolicy {
        let idx = (id & TABLE_INDEX_MASK) as usize;
        if (id & CUSTOM_BIT) != 0 {
            &*self.customs[idx]
                .as_ref()
                .expect("live custom policy entry")
                .policy
        } else {
            self.builtins[idx]
                .as_ref()
                .expect("live builtin policy entry")
                .policy
                .as_dyn()
        }
    }

    fn same_custom(&self, a: u32, b: u32) -> bool {
        let ia = (a & TABLE_INDEX_MASK) as usize;
        let ib = (b & TABLE_INDEX_MASK) as usize;
        match (self.customs.get(ia), self.customs.get(ib)) {
            (Some(Some(ea)), Some(Some(eb))) => Rc::ptr_eq(&ea.policy, &eb.policy),
            _ => false,
        }
    }
}

pub(crate) struct PolicyTable {
    inner: RefCell<PolicyTableInner>,
}

impl PolicyTable {
    pub(crate) const fn new() -> Self {
        Self {
            inner: RefCell::new(PolicyTableInner::new()),
        }
    }
}

// Owned 4-byte handle to a node's measure policy. Empty, zero-size Leaf, all
// Box, and common/spaced Flex policies carry no heap refcount and do zero work
// on clone or drop.
pub(crate) struct StoredMeasurePolicy(u32, PhantomData<*const ()>);

const _: () = assert!(
    size_of::<StoredMeasurePolicy>() == 4,
    "StoredMeasurePolicy stays 4 B"
);

impl Default for StoredMeasurePolicy {
    #[inline]
    fn default() -> Self {
        Self::empty()
    }
}

impl Clone for StoredMeasurePolicy {
    #[inline]
    fn clone(&self) -> Self {
        if is_table_id(self.0) {
            retain_table_policy(self.0);
        }
        Self(self.0, PhantomData)
    }
}

impl Drop for StoredMeasurePolicy {
    #[inline]
    fn drop(&mut self) {
        if is_table_id(self.0) {
            drop_table_policy(self.0);
        }
    }
}

impl StoredMeasurePolicy {
    #[inline]
    pub(crate) const fn empty() -> Self {
        Self(EMPTY_ID, PhantomData)
    }

    #[inline]
    const fn from_raw(id: u32) -> Self {
        Self(id, PhantomData)
    }

    #[inline]
    fn into_raw(self) -> u32 {
        let id = self.0;
        std::mem::forget(self);
        id
    }

    pub(crate) fn from_rc(policy: Rc<dyn MeasurePolicy>) -> Self {
        try_shared_policy(&*policy).unwrap_or_else(|| {
            let id = crate::thread_state::with(|state| {
                state.policies.inner.borrow_mut().insert_custom(policy)
            });
            Self::from_raw(id)
        })
    }
}

// Interior-mutable 4-byte policy slot stored directly on `LayoutParts`.
// Reads copy the `u32` ID with zero `RefCell` borrow.
pub(crate) struct StoredPolicyCell(Cell<u32>);

const _: () = assert!(
    size_of::<StoredPolicyCell>() == 4,
    "StoredPolicyCell stays 4 B"
);

impl Default for StoredPolicyCell {
    #[inline]
    fn default() -> Self {
        Self(Cell::new(EMPTY_ID))
    }
}

impl Drop for StoredPolicyCell {
    #[inline]
    fn drop(&mut self) {
        let id = *self.0.get_mut();
        if is_table_id(id) {
            drop_table_policy(id);
        }
    }
}

impl StoredPolicyCell {
    #[inline]
    pub(crate) fn new(policy: StoredMeasurePolicy) -> Self {
        Self(Cell::new(policy.into_raw()))
    }

    #[inline]
    pub(crate) fn answered_sizes(&self) -> AnsweredSizes {
        if (self.0.get() & (TAG_MASK | CUSTOM_BIT)) == (TABLE_TAG | CUSTOM_BIT) {
            AnsweredSizes::MayBreakThem
        } else {
            AnsweredSizes::KeepConstraints
        }
    }

    #[inline]
    pub(crate) fn resolve<'a>(&self, backing: &'a mut PolicyBacking) -> &'a dyn MeasurePolicy {
        let id = self.0.get();
        if id < FLEX_POOL_TAG {
            return STATIC_POLICIES[(id & 63) as usize];
        }
        if !is_table_id(id) {
            let flex =
                crate::thread_state::cells(|cells| cells.flex_pool[(id & 63) as usize].get());
            *backing = PolicyBacking::Flex(flex);
            if let PolicyBacking::Flex(policy) = backing {
                return policy;
            }
            unreachable!("Flex backing just stored");
        }
        resolve_table(id, backing)
    }

    #[inline]
    pub(crate) fn matches_policy<P: MeasurePolicy + PartialEq>(&self, policy: &P) -> bool {
        let id = self.0.get();
        let any: &dyn Any = policy;
        if any.is::<EmptyMeasurePolicy>() {
            return id == EMPTY_ID;
        }
        if let Some(boxed) = any.downcast_ref::<BoxMeasurePolicy>() {
            return id == encode_box(boxed);
        }
        if let Some(flex) = any.downcast_ref::<FlexMeasurePolicy>() {
            if id < FLEX_POOL_TAG {
                return encode_static_flex(flex) == Some(id);
            }
            if !is_table_id(id) {
                return crate::thread_state::cells(|cells| {
                    cells.flex_pool[(id & 63) as usize].get() == *flex
                });
            }
            return matches_table_policy(id, flex);
        }
        if let Some(leaf) = any.downcast_ref::<LeafMeasurePolicy>()
            && is_zero_leaf(leaf)
        {
            return id == LEAF_ZERO_ID;
        }
        is_table_id(id) && matches_table_policy(id, policy)
    }

    // Gives the node `policy`; false when it holds that one already.
    pub(crate) fn replace(&self, policy: StoredMeasurePolicy) -> bool {
        let next_id = policy.into_raw();
        let prev_id = self.0.replace(next_id);
        if prev_id == next_id {
            if is_table_id(prev_id) {
                drop_table_policy(prev_id);
            }
            return false;
        }
        let custom_mask = TAG_MASK | CUSTOM_BIT;
        let same = (prev_id & custom_mask) == custom_mask
            && (next_id & custom_mask) == custom_mask
            && same_custom_policy(prev_id, next_id);
        if is_table_id(prev_id) {
            drop_table_policy(prev_id);
        }
        !same
    }

    #[inline]
    pub(crate) fn clear(&self) {
        let prev_id = self.0.replace(EMPTY_ID);
        if is_table_id(prev_id) {
            drop_table_policy(prev_id);
        }
    }

    #[inline]
    pub(crate) fn refill(&self, policy: StoredMeasurePolicy) {
        let prev_id = self.0.replace(policy.into_raw());
        debug_assert_eq!(prev_id, EMPTY_ID, "refill expects an empty policy slot");
        if is_table_id(prev_id) {
            drop_table_policy(prev_id);
        }
    }
}

#[cold]
#[inline(never)]
fn resolve_table(id: u32, backing: &mut PolicyBacking) -> &dyn MeasurePolicy {
    *backing = crate::thread_state::with(|state| state.policies.inner.borrow().resolve_backing(id));
    match backing {
        PolicyBacking::Builtin(policy) => policy.as_dyn(),
        PolicyBacking::Custom(policy) => &**policy,
        _ => unreachable!("table backing just stored"),
    }
}

#[cold]
#[inline(never)]
fn retain_table_policy(id: u32) {
    crate::thread_state::with(|state| {
        state.policies.inner.borrow_mut().retain(id);
    });
}

#[cold]
#[inline(never)]
fn drop_table_policy(id: u32) {
    let mut dropped_custom = None;
    let _: Option<()> = crate::thread_state::try_with(|state| {
        if let Ok(mut table) = state.policies.inner.try_borrow_mut() {
            dropped_custom = table.release(id);
        }
    });
    drop(dropped_custom);
}

#[cold]
#[inline(never)]
fn matches_table_policy<P: MeasurePolicy + PartialEq>(id: u32, policy: &P) -> bool {
    crate::thread_state::with(|state| {
        let table = state.policies.inner.borrow();
        let current: &dyn Any = table.as_dyn_ref(id);
        current.downcast_ref::<P>() == Some(policy)
    })
}

#[cold]
#[inline(never)]
fn same_custom_policy(a: u32, b: u32) -> bool {
    crate::thread_state::with(|state| state.policies.inner.borrow().same_custom(a, b))
}

#[inline]
fn is_zero_leaf(policy: &LeafMeasurePolicy) -> bool {
    policy.intrinsic_size.width.to_bits() == 0 && policy.intrinsic_size.height.to_bits() == 0
}

#[inline]
fn try_shared_policy(any: &dyn Any) -> Option<StoredMeasurePolicy> {
    if any.is::<EmptyMeasurePolicy>() {
        return Some(StoredMeasurePolicy::empty());
    }
    if let Some(boxed) = any.downcast_ref::<BoxMeasurePolicy>() {
        return Some(StoredMeasurePolicy::from_raw(encode_box(boxed)));
    }
    if let Some(flex) = any.downcast_ref::<FlexMeasurePolicy>() {
        return Some(encode_flex_pool(flex).map_or_else(
            || intern_builtin(BuiltinPolicy::Flex(*flex)),
            StoredMeasurePolicy::from_raw,
        ));
    }
    if let Some(leaf) = any.downcast_ref::<LeafMeasurePolicy>() {
        return Some(if is_zero_leaf(leaf) {
            StoredMeasurePolicy::from_raw(LEAF_ZERO_ID)
        } else {
            intern_builtin(BuiltinPolicy::Leaf(leaf.clone()))
        });
    }
    if let Some(flow) = any.downcast_ref::<FlowMeasurePolicy>() {
        return Some(intern_builtin(BuiltinPolicy::Flow(flow.clone())));
    }
    if let Some(image) = any.downcast_ref::<ImageMeasurePolicy>() {
        return Some(intern_builtin(BuiltinPolicy::Image(image.clone())));
    }
    None
}

#[inline]
pub(crate) fn held_policy<P: MeasurePolicy + Clone>(policy: &P) -> StoredMeasurePolicy {
    try_shared_policy(policy).unwrap_or_else(|| insert_custom_policy(policy))
}

#[cold]
#[inline(never)]
fn insert_custom_policy<P: MeasurePolicy + Clone>(policy: &P) -> StoredMeasurePolicy {
    let rc: Rc<dyn MeasurePolicy> = Rc::new(policy.clone());
    let id = crate::thread_state::with(|state| state.policies.inner.borrow_mut().insert_custom(rc));
    StoredMeasurePolicy::from_raw(id)
}

#[cold]
#[inline(never)]
fn intern_builtin(policy: BuiltinPolicy) -> StoredMeasurePolicy {
    let id =
        crate::thread_state::with(|state| state.policies.inner.borrow_mut().intern_builtin(policy));
    StoredMeasurePolicy::from_raw(id)
}
