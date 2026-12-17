use std::cell::OnceCell;

use cranpose_core::{CompositionLocal, OwnedMutableState, StaticCompositionLocal};

pub(crate) struct EnvironmentLocals {
    pub(crate) density: OnceCell<StaticCompositionLocal<crate::Density>>,
    pub(crate) direction: OnceCell<StaticCompositionLocal<crate::LayoutDirection>>,
    pub(crate) safe_area: OnceCell<CompositionLocal<crate::EdgeInsets>>,
    pub(crate) ime: OnceCell<CompositionLocal<crate::EdgeInsets>>,
    pub(crate) clipboard: OnceCell<CompositionLocal<crate::clipboard_session::ClipboardManager>>,
    pub(crate) configuration: OnceCell<CompositionLocal<crate::Configuration>>,
    pub(crate) bring_into_view_spec: OnceCell<CompositionLocal<crate::BringIntoViewSpec>>,
    pub(crate) focus_manager: OnceCell<CompositionLocal<crate::FocusManager>>,
    pub(crate) announcer: OnceCell<CompositionLocal<crate::Announcer>>,
    pub(crate) modal_depth: OnceCell<CompositionLocal<usize>>,
    pub(crate) lazy_item_key: OnceCell<CompositionLocal<Option<u64>>>,
    pub(crate) bring_into_view: OnceCell<CompositionLocal<Option<crate::BringIntoViewResponder>>>,
    pub(crate) nested_scroll:
        OnceCell<CompositionLocal<Option<crate::nested_scroll::NestedScrollParent>>>,
    pub(crate) focus_within:
        OnceCell<CompositionLocal<Option<crate::focus_within::FocusWithinChain>>>,
    pub(crate) shared_transition:
        OnceCell<CompositionLocal<Option<crate::widgets::shared_transition::RegistryHandle>>>,
    pub(crate) shared_entry:
        OnceCell<CompositionLocal<Option<crate::widgets::shared_transition::SharedEntry>>>,
    pub(crate) selection_registrar:
        OnceCell<CompositionLocal<Option<crate::selection_container::SelectionRegistrar>>>,
    pub(crate) on_light_surface: OnceCell<CompositionLocal<bool>>,
    pub(crate) indication: OnceCell<CompositionLocal<crate::Indication>>,
    pub(crate) eye: OnceCell<CompositionLocal<Option<crate::Eye>>>,
    pub(crate) text_selection_colors: OnceCell<CompositionLocal<crate::TextSelectionColors>>,
    pub(crate) popup_registry: OnceCell<StaticCompositionLocal<crate::widgets::PopupRegistry>>,
    pub(crate) popup_viewport:
        OnceCell<StaticCompositionLocal<OwnedMutableState<cranpose_ui_graphics::Size>>>,
    pub(crate) window_content: OnceCell<StaticCompositionLocal<bool>>,
    #[cfg(feature = "localization")]
    pub(crate) translator: OnceCell<CompositionLocal<Option<crate::localization::Translator>>>,
    #[cfg(feature = "localization")]
    pub(crate) text_locales: OnceCell<CompositionLocal<Option<crate::text::LocaleList>>>,
    #[cfg(feature = "localization")]
    pub(crate) localization_controller:
        OnceCell<CompositionLocal<Option<crate::LocalizationController>>>,
}

impl EnvironmentLocals {
    pub(crate) const fn new() -> Self {
        Self {
            density: OnceCell::new(),
            direction: OnceCell::new(),
            safe_area: OnceCell::new(),
            ime: OnceCell::new(),
            clipboard: OnceCell::new(),
            configuration: OnceCell::new(),
            bring_into_view_spec: OnceCell::new(),
            focus_manager: OnceCell::new(),
            announcer: OnceCell::new(),
            modal_depth: OnceCell::new(),
            lazy_item_key: OnceCell::new(),
            bring_into_view: OnceCell::new(),
            nested_scroll: OnceCell::new(),
            focus_within: OnceCell::new(),
            shared_transition: OnceCell::new(),
            shared_entry: OnceCell::new(),
            selection_registrar: OnceCell::new(),
            on_light_surface: OnceCell::new(),
            indication: OnceCell::new(),
            eye: OnceCell::new(),
            text_selection_colors: OnceCell::new(),
            popup_registry: OnceCell::new(),
            popup_viewport: OnceCell::new(),
            window_content: OnceCell::new(),
            #[cfg(feature = "localization")]
            translator: OnceCell::new(),
            #[cfg(feature = "localization")]
            text_locales: OnceCell::new(),
            #[cfg(feature = "localization")]
            localization_controller: OnceCell::new(),
        }
    }
}

pub(crate) fn cached_local<T: Clone>(
    cell: impl FnOnce(&EnvironmentLocals) -> &OnceCell<T>,
    initialize: impl FnOnce() -> T,
) -> T {
    crate::thread_state::with_environment(|locals| cell(locals).get_or_init(initialize).clone())
}

// The value in scope of the local that `cell` keeps, read where it is kept:
// a read through a copy of the local clones and drops its handles, one of
// them atomic, at each read.
// The value in scope of an `Option<T>` local whose default is `None`: when the
// local was never created on this thread, or no provider frame is active on the
// current composer, no provider can be in scope and the read returns `None`
// without initializing the cell or walking the local stack.
#[inline]
pub(crate) fn current_optional_local<T: Clone + 'static>(
    cell: impl FnOnce(&EnvironmentLocals) -> &OnceCell<CompositionLocal<Option<T>>>,
) -> Option<T> {
    crate::thread_state::with_environment(|locals| {
        let local = cell(locals).get()?;
        if matches!(cranpose_core::current_local_stack_stamp(), Some((0, _))) {
            return None;
        }
        local.current()
    })
}
