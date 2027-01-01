//! The records a renderer draws, kept in arenas: fixed-size records in rows,
//! each record's items in one span, side arenas for what few records hold.

mod child_order;
mod content_hash;
mod facts;
mod growth_slack;
mod hash_cache;
mod heap_bytes;
mod items;
mod journal;
mod layer_head;
mod layer_props;
mod layer_ref;
mod leaf_write;
mod motion;
mod node_records;
mod overlay_layer;
#[cfg(feature = "window-damage")]
mod own_marks;
mod owned_leaves;
mod placement;
mod reach;
mod record_props;
mod record_seed;
mod recordings;
mod records;
mod shape_chunks;
mod shape_ref;
mod side_record;
mod slab;
mod solid_fills;
#[cfg(feature = "layer-tree")]
mod spec;
mod store;
mod translate_run;
mod translated_write;
mod update_log;
mod window_followers;

use child_order::ChildOrder;
pub(crate) use content_hash::OwnDrawsStamp;
use facts::Facts;
#[cfg(feature = "window-damage")]
pub use facts::OwnDrawFacts;
use hash_cache::HashCache;
pub use items::{Item, ItemKind};
pub(crate) use items::{ItemLists, Span, SpanPool};
use journal::Journal;
pub use journal::{JournalEntry, JournalRead, RecordEvent, RecordEvents};
pub(crate) use layer_head::{HeadKind, LayerHead};
pub use layer_props::LayerProps;
#[cfg(feature = "window-damage")]
pub use layer_ref::LayerOwnReach;
pub use layer_ref::{ItemRef, LayerEntries, LayerEntry, LayerRef, RecordChanges};
pub use leaf_write::Leaf;
pub(crate) use motion::MotionState;
use node_records::NodeRecords;
pub use overlay_layer::OverlayLayer;
pub use owned_leaves::OwnedLeaf;
use owned_leaves::OwnedLeaves;
pub(crate) use owned_leaves::{DrawnAs, NodeLocation, OwnedLeafFlags, OwnedLeafRef};
pub use placement::Placement;
pub use reach::{BLUR_PIXEL_SLACK, Extent, Reach, ShadowCaster};
pub use record_seed::RecordSeed;
pub(crate) use records::{
    GeoRecord, GraphicsLayerId, PropsId, RecordNode, RowStates, SideId, TransformId, TreeRecord,
    WarmRecord,
};
#[cfg(feature = "window-damage")]
pub(crate) use records::{OwnReachState, ReachState};
pub use records::{RecordFlags, RecordKind};
use shape_chunks::ShapeChunks;
pub use shape_chunks::ShapeRun;
pub use shape_ref::{RecordedShapes, ShapeRef};
use side_record::SideRecord;
pub(crate) use slab::{ChunkedSlab, Slab};
pub use solid_fills::SolidFill;
pub use store::{SceneStore, SceneVersion};
pub(crate) use translated_write::TranslatedWrite;
