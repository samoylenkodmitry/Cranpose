use cranpose_core::collections::rare::RareProperties;
use cranpose_ui::{
    CollectionInfo, LiveRegionMode, ProgressBarRangeInfo, ScrollAxisRange, SemanticsDetails,
    SemanticsNode, SemanticsWidgetRole,
};

use super::{CollectionItem, reuse_string, reuse_text, reuse_texts};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AccessibilityDetails {
    // Which of the controls drawn by its node the element is.
    pub(crate) canvas_key: Option<u64>,
    // What the control holds beside its label: the text of a field.
    pub(crate) value: Option<String>,
    pub(crate) collection_item: Option<CollectionItem>,
    pub(crate) state_description: Option<String>,
    pub(crate) click_label: Option<String>,
    /// What a long press on the control does, named for a reader. Present
    /// only when the control declared a long press at all.
    pub(crate) long_click_label: Option<String>,
    /// What the magic tap does, named for a reader. Present only when the
    /// control declared one.
    pub(crate) magic_tap_label: Option<String>,
    /// The short names Voice Control shows for the control.
    pub(crate) input_labels: Vec<String>,
    /// The language of the control's text, as a BCP 47 tag.
    pub(crate) language: Option<String>,
    pub(crate) custom_actions: Vec<String>,
    pub(crate) live_region: Option<LiveRegionMode>,
    pub(crate) progress: Option<ProgressBarRangeInfo>,
    pub(crate) adjustable: bool,
    pub(crate) vertical_scroll: Option<ScrollAxisRange>,
    pub(crate) horizontal_scroll: Option<ScrollAxisRange>,
    /// Whether a screen reader may ask this list for the row at an index.
    pub(crate) scroll_to_index: bool,
    // How many rows that index counts, when the list said so.
    pub(crate) index_count: Option<usize>,
    pub(crate) collection: Option<CollectionInfo>,
    pub(crate) pane_title: Option<String>,
    pub(crate) error: Option<String>,
    /// What using the control does or what it wants, read after the rest.
    pub(crate) hint_text: Option<String>,
    pub(crate) password: bool,
    pub(crate) expanded: Option<bool>,
    pub(crate) dismissable: bool,
    pub(crate) is_modal: bool,
    /// Where the caret of an editable field sits, or which stretch of its
    /// text is picked: the anchor and the end that moves, as byte offsets into
    /// the element's `value`. A field that holds a secret publishes none.
    pub(crate) text_selection: Option<(usize, usize)>,
    pub(crate) multiline: bool,
    pub(crate) test_tag: Option<TestTag>,
}

// The name tests find a control by (`Modifier::test_tag`). Each platform
// publishes it where its UI test tools look for one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TestTag {
    pub(crate) name: String,
    // Compose's `testTagsAsResourceId` as the node or the nearest node above
    // it sets it: Android publishes the tag as the view id resource name only
    // when it holds.
    pub(crate) as_resource_id: bool,
}

// What a node takes from the nodes above it, worked out for the node itself.
#[derive(Clone, Copy, Default)]
pub(super) struct Inherited {
    pub(super) live_region: Option<LiveRegionMode>,
    pub(super) test_tags_as_resource_id: bool,
}

impl Inherited {
    pub(super) fn at(self, node: &SemanticsNode) -> Self {
        let details = node.details();
        Self {
            live_region: details.live_region.or(self.live_region),
            test_tags_as_resource_id: details
                .test_tags_as_resource_id
                .unwrap_or(self.test_tags_as_resource_id),
        }
    }
}

impl AccessibilityDetails {
    pub(super) const NONE: Self = Self {
        canvas_key: None,
        value: None,
        collection_item: None,
        state_description: None,
        click_label: None,
        long_click_label: None,
        magic_tap_label: None,
        input_labels: Vec::new(),
        language: None,
        custom_actions: Vec::new(),
        live_region: None,
        progress: None,
        adjustable: false,
        vertical_scroll: None,
        horizontal_scroll: None,
        scroll_to_index: false,
        index_count: None,
        collection: None,
        pane_title: None,
        error: None,
        hint_text: None,
        password: false,
        expanded: None,
        dismissable: false,
        is_modal: false,
        text_selection: None,
        multiline: false,
        test_tag: None,
    };

    // How many rows a list holds, for a platform that has to name the last
    // one. A list that runs down the screen holds its rows in one column, and
    // one that runs across holds them in one row.
    #[cfg(any(
        test,
        all(feature = "desktop-shell", feature = "renderer-wgpu"),
        all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
        cranpose_web_runtime
    ))]
    pub(crate) fn row_count(&self) -> usize {
        if !self.scroll_to_index {
            return 0;
        }
        let counted = || {
            let collection = self.collection?;
            collection.rows.max(collection.columns)
        };
        self.index_count.or_else(counted).unwrap_or(0)
    }
}

impl Default for AccessibilityDetails {
    fn default() -> Self {
        Self::NONE
    }
}

impl RareProperties for AccessibilityDetails {
    const EMPTY: &'static Self = &Self::NONE;
}

pub(super) fn fill_node_details(
    held: &mut AccessibilityDetails,
    node: &SemanticsNode,
    inherited: Inherited,
    label: &str,
) {
    let details = node.details();
    *held = AccessibilityDetails {
        canvas_key: None,
        value: reuse_text(
            held.value.take(),
            details
                .text
                .as_deref()
                .or_else(|| details.editable_text.then_some(label))
                .filter(|_| !details.password)
                .filter(|value| details.editable_text || !value.is_empty()),
        ),
        collection_item: None,
        state_description: reuse_text(
            held.state_description.take(),
            details.state_description.as_deref(),
        ),
        click_label: reuse_text(held.click_label.take(), details.on_click_label.as_deref()),
        long_click_label: reuse_text(held.long_click_label.take(), long_click_label(details)),
        magic_tap_label: reuse_text(held.magic_tap_label.take(), magic_tap_label(details)),
        input_labels: reuse_texts(
            std::mem::take(&mut held.input_labels),
            details.input_labels.iter().map(String::as_str),
        ),
        language: reuse_text(held.language.take(), details.language.as_deref()),
        custom_actions: reuse_texts(
            std::mem::take(&mut held.custom_actions),
            details
                .custom_actions
                .iter()
                .map(|action| action.label.as_str()),
        ),
        live_region: inherited.live_region.or_else(|| {
            (node.widget_role == Some(SemanticsWidgetRole::Alert))
                .then_some(LiveRegionMode::Assertive)
        }),
        progress: details.progress,
        adjustable: details.set_progress.is_some(),
        vertical_scroll: details.vertical_scroll,
        horizontal_scroll: details.horizontal_scroll,
        scroll_to_index: details.scroll_to_index.is_some(),
        index_count: details
            .scroll_to_index
            .as_ref()
            .and_then(cranpose_ui::SemanticsScrollToIndex::count),
        collection: details.collection,
        pane_title: reuse_text(held.pane_title.take(), details.pane_title.as_deref()),
        error: reuse_text(held.error.take(), details.error.as_deref()),
        hint_text: reuse_text(held.hint_text.take(), details.hint_text.as_deref()),
        password: details.password,
        expanded: expansion(details),
        dismissable: details.dismiss.is_some(),
        is_modal: details.is_modal,
        text_selection: details
            .text_selection
            .filter(|_| details.editable_text && !details.password)
            .map(|range| (range.start, range.end)),
        multiline: details.multiline,
        test_tag: details.test_tag.as_deref().map(|name| TestTag {
            name: reuse_string(held.test_tag.take().map_or_default(|tag| tag.name), name),
            as_resource_id: inherited.test_tags_as_resource_id,
        }),
    };
}

/// Whether a control reads as open or as closed: one that says what closing
/// it does is open now, and one that says what opening it does is closed.
/// A control that says neither is not a thing a reader opens at all.
fn expansion(details: &SemanticsDetails) -> Option<bool> {
    details
        .collapse
        .is_some()
        .then_some(true)
        .or_else(|| details.expand.is_some().then_some(false))
}

/// What a reader reads out for a control's long press: the verb phrase the
/// app gave, and for a control that declared the action with no phrase the
/// plain words for what it is. A control with no long press gets nothing.
fn long_click_label(details: &SemanticsDetails) -> Option<&str> {
    details.on_long_click.as_ref()?;
    let named = details
        .on_long_click_label
        .as_deref()
        .filter(|label| !label.trim().is_empty());
    Some(named.unwrap_or("long press"))
}

/// What a reader lists for a control's magic tap: the verb phrase the app
/// gave, or the plain words for the gesture. A control with no magic tap
/// gets nothing.
fn magic_tap_label(details: &SemanticsDetails) -> Option<&str> {
    details.on_magic_tap.as_ref()?;
    let named = details
        .on_magic_tap_label
        .as_deref()
        .filter(|label| !label.trim().is_empty());
    Some(named.unwrap_or("magic tap"))
}
