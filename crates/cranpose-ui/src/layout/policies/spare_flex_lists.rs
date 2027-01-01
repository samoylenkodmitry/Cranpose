use std::cell::RefCell;

use cranpose_core::NodeId;
use cranpose_ui_layout::FlexParentData;

use crate::thread_state;

// Cross-axis placement rule resolved for one flex child.
#[derive(Clone, Copy)]
pub(super) enum ChildCrossPlacement {
    Start,
    Center,
    End,
    BaselineNone,
    Baseline(f32),
}

// Positive weight share and fill mode for a weighted flex child.
#[derive(Clone, Copy)]
pub(super) struct FlexWeight {
    pub(super) value: f32,
    pub(super) fill: bool,
}

// A child of a row or column while the row measures and places it.
#[derive(Clone, Copy)]
pub(super) struct FlexMeasuredChild {
    pub(super) node_id: NodeId,
    pub(super) main: f32,
    pub(super) cross: f32,
    pub(super) cross_placement: ChildCrossPlacement,
    pub(super) weight: Option<FlexWeight>,
}

const _: () = assert!(
    size_of::<FlexMeasuredChild>() <= 32,
    "FlexMeasuredChild stays within 32 bytes"
);

impl FlexMeasuredChild {
    pub(super) const ZERO: Self = Self {
        node_id: NodeId(0),
        main: 0.0,
        cross: 0.0,
        cross_placement: ChildCrossPlacement::Start,
        weight: None,
    };

    pub(super) fn weighted(data: FlexParentData, cross_placement: ChildCrossPlacement) -> Self {
        debug_assert!(
            data.has_weight(),
            "weighted FlexMeasuredChild requires positive weight"
        );
        Self {
            node_id: NodeId(0),
            main: 0.0,
            cross: 0.0,
            cross_placement,
            weight: Some(FlexWeight {
                value: data.weight,
                fill: data.fill,
            }),
        }
    }

    pub(super) fn measured(
        node_id: NodeId,
        main: f32,
        cross: f32,
        cross_placement: ChildCrossPlacement,
    ) -> Self {
        Self {
            node_id,
            main,
            cross,
            cross_placement,
            weight: None,
        }
    }
}

// The lists a row or column measures with: its children, then their sizes
// and positions along its main axis.
#[derive(Default)]
pub(super) struct FlexLists {
    pub(super) children: Vec<FlexMeasuredChild>,
    pub(super) main_sizes: Vec<f32>,
    pub(super) main_positions: Vec<f32>,
}

impl FlexLists {
    // The heap bytes the lists hold.
    fn bytes(&self) -> usize {
        self.children.capacity() * size_of::<FlexMeasuredChild>()
            + (self.main_sizes.capacity() + self.main_positions.capacity()) * size_of::<f32>()
    }
}

// The lists of a thread's rows and columns, kept between measures: one for
// each row or column that measures at once, as deep as they nest, so each
// nesting level takes back lists of its own size.
pub(crate) struct SpareFlexLists(RefCell<Spares>);

struct Spares {
    // The last set given back is on top, for the next measure to take.
    sets: Vec<FlexLists>,
    // The heap bytes of the sets.
    bytes: usize,
}

impl Spares {
    // At most this many sets: the gauntlet nests columns 48 deep, the
    // allocation test 65 rows and columns.
    const SETS: usize = 128;
    // At most this many bytes in the sets below the top one.
    const IDLE_BYTES: usize = 64 * 1024;

    // Keeps `lists` whole on top, so a row or column that measures again
    // takes back lists of its own size, and drops the largest of the other
    // sets while there are too many or they hold too many bytes.
    fn keep(&mut self, lists: FlexLists) {
        let top = lists.bytes();
        self.bytes += top;
        self.sets.push(lists);
        while self.sets.len() > Self::SETS || self.bytes - top > Self::IDLE_BYTES {
            let idle = &self.sets[..self.sets.len() - 1];
            let Some(largest) = (0..idle.len()).max_by_key(|&at| idle[at].bytes()) else {
                break;
            };
            self.bytes -= self.sets.remove(largest).bytes();
        }
    }

    fn take(&mut self) -> Option<FlexLists> {
        let lists = self.sets.pop()?;
        self.bytes -= lists.bytes();
        Some(lists)
    }
}

impl SpareFlexLists {
    pub(crate) const fn new() -> Self {
        Self(RefCell::new(Spares {
            sets: Vec::new(),
            bytes: 0,
        }))
    }

    pub(super) fn take() -> FlexLists {
        thread_state::with(|state| state.spare_flex_lists.0.borrow_mut().take()).unwrap_or_default()
    }

    pub(super) fn give(mut lists: FlexLists) {
        lists.children.clear();
        if !lists.main_sizes.is_empty() {
            lists.main_sizes.clear();
        }
        if !lists.main_positions.is_empty() {
            lists.main_positions.clear();
        }
        thread_state::with(|state| state.spare_flex_lists.0.borrow_mut().keep(lists));
    }
}
