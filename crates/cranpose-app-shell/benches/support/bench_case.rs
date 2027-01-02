use super::replaced_page::Page;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BenchCase {
    LazyMovableScroll,
    LazyMovableHeavy,
    LazyContextMenuScroll,
    MovableParentFlip,
    MovableChildren,
    MovableUnorderedDispose,
    ParkedRunOnce,
    IdleRecycleFrames,
    NodeSources,
    NodeSourcesWide,
    NodeSourcesAfterSpill,
    BlockChurn2k,
    InterleavedKeys,
    SingleInsertKeptTail,
    FrontParts { parents: usize, parts: usize },
    ReversedChildren { parents: usize },
    ReplacedPage(Page),
    SelectedTexts,
    ScrolledColumn,
    MovingRows,
    EqualClosures,
    ChangedClosures,
    ObserverManyStates,
    WrappedTextsResize,
}

impl BenchCase {
    pub(super) const NAMED: [(Self, &'static str); 33] = [
        (Self::LazyMovableScroll, "lazy_movable_scroll"),
        (Self::LazyMovableHeavy, "lazy_movable_heavy"),
        (Self::LazyContextMenuScroll, "lazy_context_menu_scroll"),
        (Self::MovableParentFlip, "movable_parent_flip"),
        (Self::MovableChildren, "movable_children"),
        (Self::MovableUnorderedDispose, "movable_unordered_dispose"),
        (Self::ParkedRunOnce, "parked_run_once"),
        (Self::IdleRecycleFrames, "idle_recycle_frames"),
        (Self::NodeSources, "node_sources"),
        (Self::NodeSourcesWide, "node_sources_wide"),
        (Self::NodeSourcesAfterSpill, "node_sources_after_spill"),
        (Self::BlockChurn2k, "block_churn_2k"),
        (Self::InterleavedKeys, "interleaved_keys"),
        (Self::SingleInsertKeptTail, "single_insert_kept_tail"),
        (
            Self::FrontParts {
                parents: 1,
                parts: 1,
            },
            "front_part",
        ),
        (
            Self::FrontParts {
                parents: 1,
                parts: 8,
            },
            "front_eight_parts",
        ),
        (
            Self::FrontParts {
                parents: 64,
                parts: 8,
            },
            "front_panels",
        ),
        (Self::ReversedChildren { parents: 1 }, "reversed_children"),
        (Self::ReversedChildren { parents: 128 }, "reversed_rows"),
        (Self::ReplacedPage(Page::Parents(256)), "recycled_parents"),
        (
            Self::ReplacedPage(Page::Parents(2048)),
            "recycled_parents_2k",
        ),
        (Self::ReplacedPage(Page::Children), "fresh_nodes"),
        (Self::ReplacedPage(Page::MeasureReaders), "measure_readers"),
        (Self::ReplacedPage(Page::OneReaderLeaves), "reader_leaves"),
        (Self::ReplacedPage(Page::FrameEffects), "frame_effects"),
        (Self::ReplacedPage(Page::Styles), "type_samples"),
        (Self::SelectedTexts, "selected_texts"),
        (Self::ScrolledColumn, "scrolled_column"),
        (Self::MovingRows, "moving_rows"),
        (Self::EqualClosures, "equal_closures"),
        (Self::ChangedClosures, "changed_closures"),
        (Self::ObserverManyStates, "observer_many_states"),
        (Self::WrappedTextsResize, "wrapped_texts_resize"),
    ];

    pub(super) fn parse(raw: &str) -> Option<Self> {
        let found = Self::NAMED.into_iter().find(|(_, name)| *name == raw);
        found.map(|(case, _)| case)
    }

    pub(super) fn name(self) -> &'static str {
        let named = Self::NAMED.into_iter().find(|(case, _)| *case == self);
        named.expect("each case has a name").1
    }
}
