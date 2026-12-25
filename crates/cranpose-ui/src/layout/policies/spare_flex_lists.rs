use std::cell::RefCell;

use cranpose_core::NodeId;
use cranpose_ui_layout::FlexParentData;

use crate::thread_state;

const WEIGHT_FILL_BIT: u32 = 1 << 31;
pub(super) const ALIGN_START: u32 = 0x7FC0_0001;
pub(super) const ALIGN_CENTER: u32 = 0x7FC0_0002;
pub(super) const ALIGN_END: u32 = 0x7FC0_0003;
pub(super) const BASELINE_NONE: u32 = 0x7FC0_0004;

// Cross-axis rule encoded inside `FlexMeasuredChild::baseline_or_align`.
pub(super) enum ChildCrossPlacement {
    Start,
    Center,
    End,
    BaselineNone,
    Baseline(f32),
}

// A child of a row or column while the row measures and places it.
#[derive(Clone, Copy)]
pub(super) struct FlexMeasuredChild {
    pub(super) node_id: NodeId,
    pub(super) main: f32,
    pub(super) cross: f32,
    baseline_or_align: u32,
    weight_bits: u32,
}

const _: () = assert!(size_of::<FlexMeasuredChild>() <= 24);

impl FlexMeasuredChild {
    pub(super) const ZERO: Self = Self {
        node_id: NodeId(0),
        main: 0.0,
        cross: 0.0,
        baseline_or_align: ALIGN_START,
        weight_bits: 0,
    };

    pub(super) fn weighted(data: FlexParentData, baseline_or_align: u32) -> Self {
        debug_assert!(
            data.has_weight(),
            "weighted FlexMeasuredChild requires positive weight"
        );
        let fill_bit = if data.fill { WEIGHT_FILL_BIT } else { 0 };
        Self {
            node_id: NodeId(0),
            main: 0.0,
            cross: 0.0,
            baseline_or_align,
            weight_bits: data.weight.to_bits() | fill_bit,
        }
    }

    pub(super) fn measured(node_id: NodeId, main: f32, cross: f32, baseline_or_align: u32) -> Self {
        Self {
            node_id,
            main,
            cross,
            baseline_or_align,
            weight_bits: 0,
        }
    }

    #[inline]
    pub(super) fn is_weighted(self) -> bool {
        self.weight_bits != 0
    }

    #[inline]
    pub(super) fn weight(self) -> f32 {
        f32::from_bits(self.weight_bits & !WEIGHT_FILL_BIT)
    }

    #[inline]
    pub(super) fn fills_weight(self) -> bool {
        (self.weight_bits & WEIGHT_FILL_BIT) != 0
    }

    #[inline]
    pub(super) fn baseline_or_align(self) -> u32 {
        self.baseline_or_align
    }

    #[inline]
    pub(super) fn wants_row_baseline(self) -> bool {
        self.baseline_or_align == BASELINE_NONE
    }

    #[inline]
    pub(super) fn cross_placement(self) -> ChildCrossPlacement {
        match self.baseline_or_align {
            ALIGN_START => ChildCrossPlacement::Start,
            ALIGN_CENTER => ChildCrossPlacement::Center,
            ALIGN_END => ChildCrossPlacement::End,
            BASELINE_NONE => ChildCrossPlacement::BaselineNone,
            bits => ChildCrossPlacement::Baseline(f32::from_bits(bits)),
        }
    }
}

// A measured child of a FlowRow or FlowColumn in whole device pixels.
#[derive(Clone, Copy)]
pub(super) struct FlowChild {
    pub(super) node_id: NodeId,
    pub(super) width_px: f32,
    pub(super) height_px: f32,
}

impl FlowChild {
    pub(super) const ZERO: Self = Self {
        node_id: NodeId(0),
        width_px: 0.0,
        height_px: 0.0,
    };
}

trait SpareBuffer: Default {
    fn clear_items(&mut self);
    fn heap_bytes(&self) -> usize;
}

// The lists a row or column measures with: its children, then their sizes
// and positions along its main axis.
#[derive(Default)]
pub(super) struct FlexLists {
    pub(super) children: Vec<FlexMeasuredChild>,
    pub(super) main_sizes: Vec<f32>,
    pub(super) main_positions: Vec<f32>,
}

impl SpareBuffer for FlexLists {
    fn clear_items(&mut self) {
        self.children.clear();
        if !self.main_sizes.is_empty() {
            self.main_sizes.clear();
        }
        if !self.main_positions.is_empty() {
            self.main_positions.clear();
        }
    }

    fn heap_bytes(&self) -> usize {
        self.children.capacity() * size_of::<FlexMeasuredChild>()
            + (self.main_sizes.capacity() + self.main_positions.capacity()) * size_of::<f32>()
    }
}

impl SpareBuffer for Vec<FlowChild> {
    fn clear_items(&mut self) {
        self.clear();
    }

    fn heap_bytes(&self) -> usize {
        self.capacity() * size_of::<FlowChild>()
    }
}

struct Spares<T, const SETS: usize, const IDLE_BYTES: usize> {
    // The last set given back is on top, for the next measure to take.
    sets: Vec<T>,
    // The heap bytes of the sets.
    bytes: usize,
}

impl<T: SpareBuffer, const SETS: usize, const IDLE_BYTES: usize> Spares<T, SETS, IDLE_BYTES> {
    // Keeps `lists` whole on top, so a layout that measures again takes back
    // lists of its own size, and drops the largest of the other sets while
    // there are too many or they hold too many bytes.
    fn keep(&mut self, lists: T) {
        let top = lists.heap_bytes();
        self.bytes += top;
        self.sets.push(lists);
        while self.sets.len() > SETS || self.bytes - top > IDLE_BYTES {
            let idle = &self.sets[..self.sets.len() - 1];
            let Some(largest) = (0..idle.len()).max_by_key(|&at| idle[at].heap_bytes()) else {
                break;
            };
            self.bytes -= self.sets.remove(largest).heap_bytes();
        }
    }

    fn take(&mut self) -> Option<T> {
        let lists = self.sets.pop()?;
        self.bytes -= lists.heap_bytes();
        Some(lists)
    }
}

struct SparePool<T, const SETS: usize, const IDLE_BYTES: usize>(
    RefCell<Spares<T, SETS, IDLE_BYTES>>,
);

impl<T: SpareBuffer, const SETS: usize, const IDLE_BYTES: usize> SparePool<T, SETS, IDLE_BYTES> {
    const fn new() -> Self {
        Self(RefCell::new(Spares {
            sets: Vec::new(),
            bytes: 0,
        }))
    }

    fn take_buf(&self) -> T {
        self.0.borrow_mut().take().unwrap_or_default()
    }

    fn give_buf(&self, mut lists: T) {
        lists.clear_items();
        self.0.borrow_mut().keep(lists);
    }
}

// The lists of a thread's rows and columns, kept between measures: one for
// each row or column that measures at once, as deep as they nest, so each
// nesting level takes back lists of its own size.
pub(crate) struct SpareFlexLists(SparePool<FlexLists, 128, { 64 * 1024 }>);

impl SpareFlexLists {
    pub(crate) const fn new() -> Self {
        Self(SparePool::new())
    }

    pub(super) fn take() -> FlexLists {
        thread_state::with(|state| state.spare_flex_lists.0.take_buf())
    }

    pub(super) fn give(lists: FlexLists) {
        thread_state::with(|state| state.spare_flex_lists.0.give_buf(lists));
    }
}

// Thread-reused child buffers for FlowRow and FlowColumn over 4 children.
pub(crate) struct SpareFlow(SparePool<Vec<FlowChild>, 64, { 64 * 1024 }>);

impl SpareFlow {
    pub(crate) const fn new() -> Self {
        Self(SparePool::new())
    }

    pub(super) fn take() -> Vec<FlowChild> {
        thread_state::with(|state| state.spare_flow_lists.0.take_buf())
    }

    pub(super) fn give(children: Vec<FlowChild>) {
        thread_state::with(|state| state.spare_flow_lists.0.give_buf(children));
    }
}
