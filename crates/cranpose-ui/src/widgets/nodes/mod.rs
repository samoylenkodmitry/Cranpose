mod cold_measurement;
pub(crate) mod layout_cells;
mod layout_dirt;
mod layout_invalidation_diag;
pub(crate) mod layout_node;
mod layout_node_registry;
mod layout_parts;
mod layout_state;
mod measurement_words;
mod node_cache;
mod node_children;
pub(crate) mod node_pool_limit;

#[cfg(target_pointer_width = "64")]
pub(crate) use cold_measurement::ColdMeasurements;
pub(crate) use cold_measurement::PolicyAnswer;
pub use cranpose_ui_layout::IntrinsicKind;
pub(crate) use layout_cells::LayoutCells;
pub(crate) use layout_dirt::LayoutDirt;
pub use layout_node::LayoutNode;
pub(crate) use layout_node_registry::{
    LayoutNodeRegistryState, ModifierLocalsTable, register_locals_table_factory,
};
pub(crate) use layout_parts::LayoutParts;
pub use layout_state::LayoutState;
pub(crate) use layout_state::{ChildPlacement, PlacementPass};
pub(crate) use measurement_words::MeasuredHold;
pub(crate) use node_cache::{
    HoldDemand, HoldUse, IntrinsicCache, KeptOrLeaf, MeasureCacheState, NodeCache, WatchedHold,
};
pub(crate) use node_children::NodeChildren;
pub use node_children::{ChildIdIter, ChildIds};
