use std::{
    cell::{Cell, OnceCell, RefCell},
    num::NonZeroU16,
    rc::{Rc, Weak},
};

use cranpose_core::{
    NodeId,
    collections::{FixedHashMap, fixed_hash_map},
};
use cranpose_ui_graphics::{DrawTextMeasurer, VectorPath};

use crate::{
    announce::Announcement,
    environment_locals::EnvironmentLocals,
    layout::policies::SpareFlexLists,
    modifier::{KeptModifiers, ModifierNodeSlices},
    render_state::{AppContext, AppContextId},
    selection_container::RegistrarInner,
    text::{draw_scope_text::DrawnTextStyles, shared_plain_text::SharedPlainText},
    text_modifier_node::RecentTextStyles,
    unhandled_keys::KeyHandler,
    widgets::{
        held_policy::RecentPolicies,
        nodes::{ChildSpanPool, PartsHandle, PartsIndex, PartsSlab},
    },
};

// Each static path string with its parse, `None` when the data does not parse.
type IconPaths = Vec<(&'static str, Option<Rc<VectorPath>>)>;

pub(crate) struct ThreadCells {
    pub(crate) current_draw_node: Cell<Option<NodeId>>,
    pub(crate) next_app_context_id: Cell<NonZeroU16>,
    pub(crate) keyboard_focus_visible: Cell<bool>,
    pub(crate) clean_slot_skips: Cell<u64>,
    pub(crate) retained_measures: Cell<u64>,
    pub(crate) last_modifier_revision: Cell<u32>,
    pub(crate) modal_counting_contexts: Cell<usize>,
    /// How many `z_index` modifier nodes are attached on this thread.
    pub(crate) z_index_nodes: Cell<usize>,
    // The `z_index` modifier nodes, plus the layout nodes whose last
    // placement gave a child a z index: while 0, nothing reorders siblings.
    pub(crate) z_order_reasons: Cell<usize>,
    // Attached modifier nodes that publish window coordinates (`WindowRectReporterNode`,
    // `SelectableTextNode`, `TextFieldModifierNode`): while 0, scene lowering skips
    // propagating ancestor window transforms.
    pub(crate) window_geometry_sinks: Cell<usize>,
    pub(crate) last_unhandled_key_handler_id: Cell<u64>,
    /// Whether the shell on this thread runs idle prefetch passes
    /// ([`crate::set_idle_prefetch_passes`]).
    pub(crate) idle_prefetch_passes: Cell<bool>,
    pub(crate) active_app_context_id: Cell<u16>,
    pub(crate) active_density_bits: Cell<u32>,
    pub(crate) active_font_scale_curve: Cell<crate::font_scale::FontScaleCurve>,
    pub(crate) active_text_scale_fingerprint: Cell<u32>,
    pub(crate) active_text_generation: Cell<u64>,
    pub(crate) active_host_scale_epoch: Cell<u64>,
    pub(crate) cached_layout_env_stack_id: Cell<u64>,
    pub(crate) cached_layout_env_static_epoch: Cell<u64>,
    pub(crate) cached_layout_env_host_epoch: Cell<u64>,
    pub(crate) cached_layout_env: Cell<crate::widgets::layout::LayoutEnvironment>,
    pub(crate) layout_read_depth: Cell<u32>,
    pub(crate) has_pending_parts_reclaim: Cell<bool>,
    pub(crate) has_deferred_child_spans: Cell<bool>,
}

const _: () = assert!(
    !std::mem::needs_drop::<ThreadCells>(),
    "ThreadCells must remain non-Drop"
);

impl ThreadCells {
    const fn new() -> Self {
        Self {
            current_draw_node: Cell::new(None),
            next_app_context_id: Cell::new(NonZeroU16::MIN),
            keyboard_focus_visible: Cell::new(false),
            clean_slot_skips: Cell::new(0),
            retained_measures: Cell::new(0),
            last_modifier_revision: Cell::new(0),
            modal_counting_contexts: Cell::new(0),
            z_index_nodes: Cell::new(0),
            z_order_reasons: Cell::new(0),
            window_geometry_sinks: Cell::new(0),
            last_unhandled_key_handler_id: Cell::new(0),
            idle_prefetch_passes: Cell::new(false),
            active_app_context_id: Cell::new(0),
            active_density_bits: Cell::new(1.0_f32.to_bits()),
            active_font_scale_curve: Cell::new(crate::font_scale::FontScaleCurve::linear(1.0)),
            active_text_scale_fingerprint: Cell::new(0),
            active_text_generation: Cell::new(0),
            active_host_scale_epoch: Cell::new(1),
            cached_layout_env_stack_id: Cell::new(u64::MAX),
            cached_layout_env_static_epoch: Cell::new(0),
            cached_layout_env_host_epoch: Cell::new(0),
            cached_layout_env: Cell::new(crate::widgets::layout::LayoutEnvironment::DEFAULT),
            layout_read_depth: Cell::new(0),
            has_pending_parts_reclaim: Cell::new(false),
            has_deferred_child_spans: Cell::new(false),
        }
    }
}

pub(crate) struct UiThreadState {
    pub(crate) environment: EnvironmentLocals,
    /// While a focus move runs, the focus observers it left with no focused
    /// target; `None` outside a move.
    pub(crate) left_in_focus_move:
        RefCell<Option<Vec<Rc<crate::focus_within::FocusWithinObserver>>>>,
    pub(crate) app_context_stack: RefCell<Vec<Weak<AppContext>>>,
    pub(crate) app_contexts: RefCell<FixedHashMap<AppContextId, Weak<AppContext>>>,
    pub(crate) active_selection: RefCell<Weak<RegistrarInner>>,
    pub(crate) recent_text_styles: RefCell<RecentTextStyles>,
    #[cfg(feature = "localization")]
    pub(crate) localized_text_styles: RefCell<crate::localization::LocalizedTextStyles>,
    pub(crate) drawn_text_styles: RefCell<DrawnTextStyles>,
    pub(crate) shared_plain_texts: RefCell<cranpose_ui_graphics::ContentPool<SharedPlainText>>,
    // Each icon's path data parsed once, for every icon that draws it.
    pub(crate) icon_paths: RefCell<IconPaths>,
    pub(crate) pending_announcements: RefCell<Vec<Announcement>>,
    pub(crate) unhandled_key_handlers: RefCell<Vec<(u64, KeyHandler)>>,
    pub(crate) empty_slices: OnceCell<Rc<ModifierNodeSlices>>,
    pub(crate) recent_policies: RecentPolicies,
    pub(crate) parts_slab: RefCell<PartsSlab>,
    pub(crate) pending_parts_reclaim: RefCell<Vec<PartsHandle>>,
    pub(crate) child_spans: RefCell<ChildSpanPool>,
    // Interned non-default layout-node densities (`0` is `Density::default()`,
    // `1..=2` sit in `node_densities_fast`, `3..` in `node_densities_extra`)
    // and coordinator-chain scale bits (`0` is `1.0_f32`).
    pub(crate) node_densities_fast: [Cell<Option<crate::density::Density>>; 2],
    pub(crate) node_densities_extra: RefCell<Vec<crate::density::Density>>,
    pub(crate) chain_scales_fast: [Cell<u32>; 2],
    pub(crate) chain_scales_extra: RefCell<Vec<u32>>,
    pub(crate) draw_text_measurer: OnceCell<Rc<dyn DrawTextMeasurer>>,
    pub(crate) spare_flex_lists: SpareFlexLists,
    #[expect(
        clippy::vec_box,
        reason = "recycles heap-allocated Box<MultiSlice> buffers for PooledMultiSlice"
    )]
    pub(crate) spare_multi_slices: RefCell<Vec<Box<crate::modifier::MultiSlice>>>,
    pub(crate) rare_layout_cells: RefCell<FixedHashMap<PartsIndex, (crate::modifier::Point, f32)>>,
    pub(crate) rare_chain_inner_sizes: RefCell<FixedHashMap<PartsIndex, crate::modifier::Size>>,
    pub(crate) child_parent_data:
        RefCell<FixedHashMap<PartsIndex, crate::modifier::SharedParentData>>,
    pub(crate) child_subcompose_slots:
        RefCell<FixedHashMap<PartsIndex, crate::subcompose_layout::SubcomposeSlot>>,
    pub(crate) rare_text_measured_widths: RefCell<FixedHashMap<usize, (f32, f32)>>,
    pub(crate) kept_modifiers: KeptModifiers,
    pub(crate) z_index_child_counts: RefCell<FixedHashMap<PartsIndex, u32>>,
    pub(crate) rare_chain_states: RefCell<crate::modifier::RareChainStates>,
}

impl UiThreadState {
    const fn new() -> Self {
        Self {
            environment: EnvironmentLocals::new(),
            left_in_focus_move: RefCell::new(None),
            app_context_stack: RefCell::new(Vec::new()),
            app_contexts: RefCell::new(fixed_hash_map()),
            active_selection: RefCell::new(Weak::new()),
            recent_text_styles: RefCell::new(RecentTextStyles::new()),
            #[cfg(feature = "localization")]
            localized_text_styles: RefCell::new(crate::localization::LocalizedTextStyles::new()),
            drawn_text_styles: RefCell::new(DrawnTextStyles::new()),
            shared_plain_texts: RefCell::new(cranpose_ui_graphics::ContentPool::new()),
            icon_paths: RefCell::new(Vec::new()),
            pending_announcements: RefCell::new(Vec::new()),
            unhandled_key_handlers: RefCell::new(Vec::new()),
            empty_slices: OnceCell::new(),
            recent_policies: RecentPolicies::new(),
            parts_slab: RefCell::new(PartsSlab::new()),
            pending_parts_reclaim: RefCell::new(Vec::new()),
            child_spans: RefCell::new(ChildSpanPool::new()),
            node_densities_fast: [Cell::new(None), Cell::new(None)],
            node_densities_extra: RefCell::new(Vec::new()),
            chain_scales_fast: [Cell::new(0), Cell::new(0)],
            chain_scales_extra: RefCell::new(Vec::new()),
            draw_text_measurer: OnceCell::new(),
            spare_flex_lists: SpareFlexLists::new(),
            spare_multi_slices: RefCell::new(Vec::new()),
            rare_layout_cells: RefCell::new(fixed_hash_map()),
            rare_chain_inner_sizes: RefCell::new(fixed_hash_map()),
            child_parent_data: RefCell::new(fixed_hash_map()),
            child_subcompose_slots: RefCell::new(fixed_hash_map()),
            rare_text_measured_widths: RefCell::new(fixed_hash_map()),
            kept_modifiers: RefCell::new(Vec::new()),
            z_index_child_counts: RefCell::new(fixed_hash_map()),
            rare_chain_states: RefCell::new(crate::modifier::RareChainStates::new()),
        }
    }
}

thread_local! {
    static CELLS: ThreadCells = const { ThreadCells::new() };
    static STATE: UiThreadState = const { UiThreadState::new() };
}

#[inline]
pub(crate) fn cells<R>(f: impl FnOnce(&ThreadCells) -> R) -> R {
    CELLS.with(f)
}

#[inline]
pub(crate) fn try_cells<R>(f: impl FnOnce(&ThreadCells) -> R) -> Option<R> {
    CELLS.try_with(f).ok()
}

// Fast live-thread access to `STATE` without `with_or_fresh`'s `Option`
// wrapper; callers that can run from a `Drop` during thread exit must use
// `with` or `try_with` instead.
#[inline]
pub(crate) fn with_state<R>(f: impl FnOnce(&UiThreadState) -> R) -> R {
    STATE.with(f)
}

#[inline]
pub(crate) fn with<R>(f: impl FnOnce(&UiThreadState) -> R) -> R {
    cranpose_core::with_or_fresh(&STATE, UiThreadState::new, f)
}

#[inline]
pub(crate) fn try_with<R>(f: impl FnOnce(&UiThreadState) -> R) -> Option<R> {
    STATE.try_with(f).ok()
}

pub(crate) fn with_environment<R>(f: impl FnOnce(&EnvironmentLocals) -> R) -> R {
    with(|state| f(&state.environment))
}
