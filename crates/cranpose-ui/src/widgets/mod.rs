//! UI Widget components

pub mod animate_scroll;
pub mod animated_content;
pub mod animated_visibility;
pub mod backdrop_ink;
pub mod basic_text_field;
pub mod box_widget;
pub mod button;
pub mod canvas;
pub(crate) mod caret_handle;
pub mod clickable_text;
pub mod column;
pub mod crossfade;
pub mod dialog;
mod field_menu;
pub mod flex_box;
pub mod flow;
pub mod foreach;
pub mod grid;
pub(crate) mod held_policy;
pub mod icon;
pub mod image;
/// Content that is not text inside a line of text.
pub mod inline_text_content;
mod laid_caret;
pub mod layout;
pub mod lazy_list;
pub mod linked_text;
#[cfg(feature = "lottie")]
pub mod lottie;
pub mod loupe;
/// Layout node types that the layout widgets emit.
pub mod nodes;
pub mod padding_values;
pub mod pager;
pub mod popup;
pub mod popup_placement;
pub mod progress_indicator;
pub mod row;
pub mod scaffold;
pub mod scopes;
pub mod scrollbar;
pub mod secure_text_field;
pub mod selection_container;
pub mod selection_handle;
pub mod shared_transition;
pub mod size_change;
pub mod slider;
pub mod spacer;
pub mod swipe_to_dismiss;
pub mod text;
mod text_menu_keys;
pub mod text_selection_menu;
pub mod wear;

pub use animate_scroll::AnimateScroll;
pub use animated_content::{
    AnimatedContent, AnimatedContentWithKey, ContentSeek, ContentTransform,
    SeekableAnimatedContent, SizeTransform,
};
pub use animated_visibility::*;
pub use backdrop_ink::*;
pub use basic_text_field::*;
pub use box_widget::*;
pub use button::*;
pub use canvas::*;
pub use caret_handle::CaretHandle;
pub use clickable_text::*;
pub use column::*;
pub use crossfade::*;
pub use dialog::*;
pub use flex_box::*;
pub use flow::*;
pub use foreach::*;
pub use grid::*;
pub use icon::*;
pub use image::*;
pub use inline_text_content::*;
pub use layout::*;
pub use lazy_list::*;
pub use linked_text::*;
#[cfg(feature = "lottie")]
pub use lottie::*;
pub use loupe::*;
pub use nodes::*;
pub use padding_values::*;
pub use pager::*;
pub use popup::*;
pub use popup_placement::{
    AnchorPlacement, PlacedPopup, PopupArea, PopupCandidate, PopupClamp, PopupCrossAlign,
    PopupSide, place_at_point, place_beside_anchor, place_over_anchor,
};
pub use progress_indicator::*;
pub use row::*;
pub use scaffold::*;
pub use scopes::*;
pub use scrollbar::*;
pub use secure_text_field::*;
pub use selection_container::*;
pub use selection_handle::*;
pub use shared_transition::{SharedBounds, SharedElement, SharedTransitionLayout};
pub use size_change::*;
pub use slider::*;
pub use spacer::*;
pub use swipe_to_dismiss::*;
pub use text::*;
pub use text_selection_menu::*;
