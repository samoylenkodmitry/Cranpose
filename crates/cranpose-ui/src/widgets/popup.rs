//! Top-level overlay / `Popup` primitive.
//!
//! Compose parity with `androidx.compose.ui.window.Popup`: content composed
//! inside a [`Popup`] renders in a top-level overlay that draws above all
//! normal content and is **not** clipped by the bounds of the ancestor the
//! call site sits under. This is what lets a text field's selection handles
//! hang below the last line, and a contextual menu float above a selection,
//! without being cut off by a scrolling parent's clip rectangle.
//!
//! # How it works
//!
//! Composition is single-rooted and both paint order and hit-test order are
//! derived purely from tree position (later sibling = on top, and a node is
//! only clipped by an ancestor that opted into `clip_to_bounds`). Therefore the
//! only way for content to draw above *everything* and escape *any* ancestor
//! clip is to be composed as a last-order sibling directly under an unclipped
//! root. [`PopupHost`] provides exactly that root: it wraps the whole app in an
//! unclipped, viewport-filling `Box` and renders every registered popup as a
//! trailing child, positioned absolutely at its anchor.
//!
//! [`Popup`] itself emits **no node at its call site**. Instead it registers
//! its `(position, content)` into a [`PopupRegistry`] carried down the tree by
//! a `CompositionLocal`; the enclosing [`PopupHost`] reads that registry and
//! composes the content at the root. Registration/teardown is reactive:
//! adding or removing a popup recomposes the list. Moving or refreshing one
//! popup recomposes its own layer, keeping nested popups from invalidating
//! their parents as their content changes.
//!
//! A window root ([`Modifier::window_root`]) hosts the popups composed in
//! its window the same way: its last child is the window's popup layer,
//! which covers the window and which the window root's measure policy does
//! not lay out. A popup composed in a window therefore draws and takes taps
//! in that window.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    CapturedCompositionContext, CompositionLocalProvider, MutableState, OwnedMutableState,
    SideEffect, StaticCompositionLocal, ownedMutableStateOf, remember, staticCompositionLocalOf,
    with_current_composer,
};
use cranpose_foundation::PointerEventKind;
use cranpose_ui_graphics::{Point, Rect, Size};

use super::box_widget::{Box, BoxSpec};
use crate::{
    KeyEvent, PointerInputScope, composable,
    modifier::{Modifier, WindowPopupLayer},
};

/// One registered popup: a stable id, its absolute top-left position (logical
/// px, in [`PopupHost`] space, i.e. window coordinates) and its content.
#[derive(Clone)]
struct PopupEntry {
    id: u64,
    data: OwnedMutableState<PopupContent>,
}

impl PartialEq for PopupEntry {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.data.handle() == other.data.handle()
    }
}

#[derive(Clone)]
struct PopupContent {
    position: PopupPosition,
    content: Rc<dyn Fn()>,
    dismissal: Dismissal,
    /// The composition locals at the popup's call site, which its content
    /// reads where the host composes it.
    locals: CapturedCompositionContext,
}

// How a popup closes by an outside tap, Escape or a reader.
#[derive(Clone)]
enum Dismissal {
    // It does not.
    Never,
    // It closes. While it is open a reader stays inside, and on the web it
    // holds the focus.
    Modal(Rc<dyn Fn()>),
    // It closes. The focus stays with what the popup serves, and the popup
    // takes the keys that `keys` answers.
    BesideFocus {
        on_dismiss: Rc<dyn Fn()>,
        keys: MenuKeyHandler,
    },
}

// Whether a popup takes a key.
pub(super) type MenuKeyHandler = Rc<dyn Fn(&KeyEvent) -> bool>;

impl Dismissal {
    fn on_dismiss(&self) -> Option<&Rc<dyn Fn()>> {
        match self {
            Self::Never => None,
            Self::Modal(on_dismiss) | Self::BesideFocus { on_dismiss, .. } => Some(on_dismiss),
        }
    }

    fn closes(&self) -> bool {
        !matches!(self, Self::Never)
    }
}

impl PartialEq for Dismissal {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Never, Self::Never) => true,
            (Self::Modal(left), Self::Modal(right)) => Rc::ptr_eq(left, right),
            (
                Self::BesideFocus { on_dismiss, keys },
                Self::BesideFocus {
                    on_dismiss: other_dismiss,
                    keys: other_keys,
                },
            ) => Rc::ptr_eq(on_dismiss, other_dismiss) && Rc::ptr_eq(keys, other_keys),
            _ => false,
        }
    }
}

// Where a popup sits in the window.
#[derive(Clone)]
enum PopupPosition {
    // The place its composition named.
    At(Point),
    // The place the closure names as the scene updates: it follows a node
    // in the frame that moves the node.
    Following(Rc<dyn Fn() -> Point>),
}

impl PartialEq for PopupPosition {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::At(left), Self::At(right)) => left == right,
            (Self::Following(left), Self::Following(right)) => Rc::ptr_eq(left, right),
            _ => false,
        }
    }
}

impl PopupPosition {
    // The modifier that puts a popup's content at this place.
    fn modifier(self) -> Modifier {
        match self {
            Self::At(at) => Modifier::empty().absolute_offset(at.x, at.y),
            Self::Following(at) => Modifier::empty().absolute_offset_following_window(move || at()),
        }
    }
}

impl PartialEq for PopupContent {
    fn eq(&self, other: &Self) -> bool {
        self.position == other.position
            && Rc::ptr_eq(&self.content, &other.content)
            && self.dismissal == other.dismissal
    }
}

struct PopupRegistryState {
    entries: RefCell<Vec<PopupEntry>>,
    next_id: Cell<u64>,
    revision: Option<OwnedMutableState<u64>>,
    render_overlay: Cell<Option<fn(&PopupRegistry)>>,
}

/// Shared, cheaply-cloneable handle to the popup registry provided by the
/// nearest [`PopupHost`].
#[derive(Clone)]
pub struct PopupRegistry {
    inner: Rc<PopupRegistryState>,
}

impl PartialEq for PopupRegistry {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

#[derive(Default)]
pub(crate) struct HostedPopupRegistries {
    registries: RefCell<Vec<std::rc::Weak<PopupRegistryState>>>,
}

/// Closes the dismissable popup on top of the most recent host, the way an
/// outside tap would, for a screen reader's escape gesture or an Escape key
/// with no dialog open. Answers whether a popup was there to close.
pub fn dismiss_top_popup() -> bool {
    let dismissal = top_dismissal();
    let on_dismiss = dismissal.as_ref().and_then(Dismissal::on_dismiss);
    if let Some(on_dismiss) = on_dismiss {
        on_dismiss();
    }
    on_dismiss.is_some()
}

/// Offers `event` to the popup that [`dismiss_top_popup`] would close, when it
/// leaves the focus with the text it serves, as a text menu does. Answers
/// whether the popup took the event.
pub fn offer_key_to_popup(event: &KeyEvent) -> bool {
    match top_dismissal() {
        Some(Dismissal::BesideFocus { keys, .. }) => keys(event),
        _ => false,
    }
}

// How the dismissable popup on top of the most recent host closes.
fn top_dismissal() -> Option<Dismissal> {
    crate::render_state::with_hosted_popup_registries(|hosted| {
        let mut hosted = hosted.registries.borrow_mut();
        hosted.retain(|registry| registry.strong_count() > 0);
        hosted.iter().rev().find_map(|registry| {
            let registry = registry.upgrade()?;
            let entries = registry.entries.borrow();
            entries.iter().rev().find_map(|entry| {
                let dismissal = entry.data.get_non_reactive().dismissal;
                dismissal.closes().then_some(dismissal)
            })
        })
    })
}

/// Whether a dismissable popup is open on any host. Reading this in a
/// composable subscribes to every host's revision, so the reader recomposes
/// when a popup opens or closes.
pub fn dismissable_popup_open() -> bool {
    crate::render_state::with_hosted_popup_registries(|hosted| hosted.dismissable_open(true))
}

impl HostedPopupRegistries {
    /// Whether a dismissable popup is open on one of the hosts. With
    /// `subscribe`, the reading composable recomposes when a popup opens or
    /// closes; code outside composition has no reader to subscribe.
    pub(crate) fn dismissable_open(&self, subscribe: bool) -> bool {
        self.registries.borrow().iter().any(|registry| {
            let Some(registry) = registry.upgrade() else {
                return false;
            };
            if subscribe && let Some(revision) = registry.revision.as_ref() {
                let _ = revision.value();
            }
            registry
                .entries
                .borrow()
                .iter()
                .any(|entry| entry.data.get_non_reactive().dismissal.closes())
        })
    }
}

impl PopupRegistry {
    fn hosted() -> Self {
        let inner = Rc::new(PopupRegistryState {
            entries: RefCell::new(Vec::new()),
            next_id: Cell::new(0),
            revision: Some(ownedMutableStateOf(0u64)),
            render_overlay: Cell::new(None),
        });
        crate::render_state::with_hosted_popup_registries(|hosted| {
            hosted.registries.borrow_mut().push(Rc::downgrade(&inner));
        });
        Self { inner }
    }

    fn detached() -> Self {
        Self {
            inner: Rc::new(PopupRegistryState {
                entries: RefCell::new(Vec::new()),
                next_id: Cell::new(0),
                revision: None,
                render_overlay: Cell::new(None),
            }),
        }
    }

    fn allocate_id(&self) -> u64 {
        let id = self.inner.next_id.get();
        self.inner.next_id.set(id.wrapping_add(1));
        id
    }

    fn bump(&self) {
        if let Some(revision) = self.inner.revision.as_ref() {
            revision.update(|value| *value = value.wrapping_add(1));
        }
    }

    fn upsert(
        &self,
        id: u64,
        position: PopupPosition,
        content: Rc<dyn Fn()>,
        dismissal: Dismissal,
        locals: CapturedCompositionContext,
    ) {
        let next = PopupContent {
            position,
            content,
            dismissal,
            locals,
        };
        let mut entries = self.inner.entries.borrow_mut();
        if let Some(existing) = entries.iter_mut().find(|entry| entry.id == id) {
            let state = existing.data.clone();
            let dismiss_changed =
                state.get_non_reactive().dismissal.closes() != next.dismissal.closes();
            drop(entries);
            state.set(next);
            if dismiss_changed {
                self.bump();
            }
        } else {
            entries.push(PopupEntry {
                id,
                data: ownedMutableStateOf(next),
            });
            drop(entries);
            self.inner.render_overlay.set(Some(render_popup_entries));
            self.bump();
        }
    }

    fn remove(&self, id: u64) {
        let mut entries = self.inner.entries.borrow_mut();
        let before = entries.len();
        entries.retain(|entry| entry.id != id);
        let changed = entries.len() != before;
        drop(entries);
        if changed {
            self.bump();
        }
    }

    fn subscribe(&self) {
        if let Some(revision) = self.inner.revision.as_ref() {
            let _ = revision.value();
        }
    }

    fn snapshot(&self) -> Vec<PopupEntry> {
        self.inner.entries.borrow().clone()
    }
}

fn local_popup_registry() -> StaticCompositionLocal<PopupRegistry> {
    crate::environment_locals::cached_local(
        |locals| &locals.popup_registry,
        || staticCompositionLocalOf(PopupRegistry::detached),
    )
}

/// The [`PopupHost`]'s live measured viewport size (logical px), published on
/// every measure pass through observable state. Overlay content recomposes
/// when the host is first measured or resized, keeping its bounds in the window;
/// `Size::ZERO` means "not measured yet" (or no host) — treat as unclamped.
pub fn local_popup_viewport() -> StaticCompositionLocal<OwnedMutableState<Size>> {
    crate::environment_locals::cached_local(
        |locals| &locals.popup_viewport,
        || staticCompositionLocalOf(|| ownedMutableStateOf(Size::ZERO)),
    )
}

/// Installs the top-level overlay layer and composes `content` beneath it.
///
/// Wrap an application's root content in a single `PopupHost` so that any
/// [`Popup`] composed anywhere inside `content` renders in the overlay, above
/// everything and clipped only by the viewport. The host itself is an
/// unclipped, viewport-filling `Box`; the app content is its first child and
/// each registered popup is a trailing child (drawn last, hit-tested first).
#[composable]
pub fn PopupHost<F>(content: F)
where
    F: FnMut() + 'static,
{
    let (registry, viewport) = remember_host();
    Box(
        layer_modifier(viewport.handle()),
        BoxSpec::default(),
        move || {
            let registry = registry.clone();
            CompositionLocalProvider(host_locals(&registry, &viewport), || {
                content();
                PopupOverlay(registry.clone());
            });
        },
    );
}

// Composes the content of a window root with a popup layer of the window's
// own as its last child, so a popup composed in the window draws and takes
// taps there. The layer covers the window; the window root's measure policy
// lays out the other children only.
pub(crate) fn compose_window_content(
    mut provided: Vec<cranpose_core::ProvidedValue>,
    content: &mut dyn FnMut(),
) {
    let (registry, viewport) = remember_host();
    provided.extend(host_locals(&registry, &viewport));
    CompositionLocalProvider(provided, || {
        content();
        WindowPopups(registry, viewport.handle());
    });
}

#[composable]
fn WindowPopups(registry: PopupRegistry, viewport: MutableState<Size>) {
    Box(
        layer_modifier(viewport).layout_data(WindowPopupLayer),
        BoxSpec::default(),
        move || PopupOverlay(registry.clone()),
    );
}

// The registry and the measured viewport of a popup host, remembered where
// it composes.
fn remember_host() -> (PopupRegistry, OwnedMutableState<Size>) {
    let registry = remember(PopupRegistry::hosted).with(PopupRegistry::clone);
    let viewport = remember(|| ownedMutableStateOf(Size::ZERO)).with(Clone::clone);
    (registry, viewport)
}

// The composition locals a popup host provides its content.
fn host_locals(
    registry: &PopupRegistry,
    viewport: &OwnedMutableState<Size>,
) -> [cranpose_core::ProvidedValue; 2] {
    [
        local_popup_registry().provides(registry.clone()),
        local_popup_viewport().provides(viewport.clone()),
    ]
}

// The box a host lays its popups out in: the whole viewport, whose size it
// publishes.
fn layer_modifier(viewport: MutableState<Size>) -> Modifier {
    Modifier::empty()
        .fill_max_size()
        .report_size_state(viewport)
}

#[composable]
fn PopupOverlay(registry: PopupRegistry) {
    registry.subscribe();
    if let Some(render) = registry.inner.render_overlay.get() {
        render(&registry);
    }
}

fn render_popup_entries(registry: &PopupRegistry) {
    for entry in registry.snapshot() {
        cranpose_core::key(entry.id, || PopupLayer(entry));
    }
}

#[composable]
fn PopupLayer(entry: PopupEntry) {
    let data = entry.data.get();
    let is_modal = matches!(data.dismissal, Dismissal::Modal(_));
    let dismiss = data.dismissal.on_dismiss().cloned();
    if let Some(on_dismiss) = dismiss.clone() {
        Box(
            Modifier::empty()
                .fill_max_size()
                .then(popup_scrim_pointer_input(entry.id, on_dismiss)),
            BoxSpec::default(),
            || {},
        );
    }
    let (content, locals) = (data.content, data.locals);
    Box(
        data.position.modifier().stable_semantics(move |config| {
            config.is_modal = is_modal;
            config.dismiss = dismiss.clone().map(|dismiss| {
                cranpose_foundation::SemanticsDismiss::new(move || {
                    dismiss();
                    true
                })
            });
        }),
        BoxSpec::default(),
        move || {
            with_current_composer(|composer| {
                composer.with_captured_locals(&locals, |_| {
                    crate::nested_scroll::without_nested_scroll(|| content());
                });
            });
        },
    );
}

/// Modal outside-tap handling for dismissable popups. Consuming Down prevents
/// lower z-order siblings from joining the shell's captured hit path; consuming
/// every follow-up keeps the entire gesture inside the overlay even when the
/// dismiss callback removes the popup on release.
fn popup_scrim_pointer_input(id: u64, on_dismiss: Rc<dyn Fn()>) -> Modifier {
    Modifier::empty().pointer_input(id, move |scope: PointerInputScope| {
        let on_dismiss = Rc::clone(&on_dismiss);
        async move {
            scope
                .await_pointer_event_scope(|await_scope| async move {
                    let mut pressed = false;
                    loop {
                        let event = await_scope.await_pointer_event().await;
                        match event.kind {
                            PointerEventKind::Down => {
                                crate::selection_press::keep_selection();
                                pressed = true;
                                event.consume();
                            }
                            PointerEventKind::Move => event.consume(),
                            PointerEventKind::Up => {
                                let should_dismiss = pressed && !event.is_consumed();
                                pressed = false;
                                event.consume();
                                if should_dismiss {
                                    on_dismiss();
                                }
                            }
                            PointerEventKind::Cancel => {
                                pressed = false;
                                event.consume();
                            }
                            _ => {}
                        }
                    }
                })
                .await;
        }
    })
}

/// Composes `content` in the top-level overlay layer, positioned at
/// `anchor` shifted by `offset` (logical px, window coordinates).
///
/// The content is not clipped by the ancestor bounds of the `Popup` call site
/// and draws above all normal content. Requires an enclosing [`PopupHost`]
/// (installed at the app root) or window root, whose window it draws in;
/// without one the call is inert.
///
/// `anchor` is supplied by the caller (there is no automatic
/// `onGloballyPositioned` yet) — derive it from a pointer position, a tracked
/// layout rect, or a text-field caret/selection geometry.
#[composable]
pub fn Popup<F>(anchor: Rect, offset: Point, content: F)
where
    F: Fn() + 'static,
{
    popup_impl(
        PopupPosition::At(placed(anchor, offset)),
        Dismissal::Never,
        Rc::new(content),
    );
}

// A [`Popup`] at the window position `at` names as the scene updates, which
// follows a node in the frame that moves the node.
#[composable]
pub(crate) fn PopupFollowing<F>(at: impl Fn() -> Point + 'static, content: F)
where
    F: Fn() + 'static,
{
    popup_impl(
        PopupPosition::Following(Rc::new(at)),
        Dismissal::Never,
        Rc::new(content),
    );
}

// A dismissable popup at the window position `at` that leaves the focus with
// the field or the container it serves. `keys` answers whether it takes a key.
#[composable(no_skip)]
pub(super) fn PopupBesideFocus<F>(
    at: Point,
    on_dismiss: Rc<dyn Fn()>,
    keys: MenuKeyHandler,
    content: F,
) where
    F: Fn() + 'static,
{
    popup_impl(
        PopupPosition::At(at),
        Dismissal::BesideFocus { on_dismiss, keys },
        Rc::new(content),
    );
}

// The place of a popup at `anchor` shifted by `offset`.
fn placed(anchor: Rect, offset: Point) -> Point {
    Point {
        x: anchor.x + offset.x,
        y: anchor.y + offset.y,
    }
}

/// Renders `anchor_content` normally and, while `expanded`, places
/// `popup_content` relative to the anchor's measured window rectangle.
#[composable]
pub fn PopupAnchored<A, P>(
    modifier: Modifier,
    expanded: bool,
    offset: Point,
    anchor_content: A,
    popup_content: P,
) -> cranpose_core::NodeId
where
    A: Fn() + 'static,
    P: Fn() + 'static,
{
    let anchor = cranpose_core::rememberMutableStateOf(|| {
        Rect::from_origin_size(
            Point { x: 0.0, y: 0.0 },
            Size {
                width: 0.0,
                height: 0.0,
            },
        )
    });
    let measured = modifier.report_window_rect_state(anchor);
    let anchor_content = Rc::new(anchor_content);
    let popup_content = Rc::new(popup_content);
    Box(measured, BoxSpec::default(), move || {
        anchor_content();
        if expanded {
            let popup_content = Rc::clone(&popup_content);
            Popup(anchor.get(), offset, move || popup_content());
        }
    })
}

/// A [`Popup`] with an outside-tap dismissal: the host renders a
/// viewport-filling scrim beneath the content that calls `on_dismiss` — the
/// analogue of Compose's `Popup(onDismissRequest = …)`. Menus and pickers use
/// this; anchored chrome like selection handles uses plain [`Popup`].
#[composable]
pub fn PopupDismissable<F>(anchor: Rect, offset: Point, on_dismiss: impl Fn() + 'static, content: F)
where
    F: Fn() + 'static,
{
    PopupDismissableWhen(true, anchor, offset, on_dismiss, content);
}

/// A dismissable popup whose modal scrim can be disabled without unmounting
/// its visual content. Controls with an exit animation use this to stop
/// intercepting the rest of the UI as soon as dismissal begins while their
/// popup surface finishes animating out.
#[composable]
pub fn PopupDismissableWhen<F>(
    dismissable: bool,
    anchor: Rect,
    offset: Point,
    on_dismiss: impl Fn() + 'static,
    content: F,
) where
    F: Fn() + 'static,
{
    let dismissal = if dismissable {
        Dismissal::Modal(Rc::new(on_dismiss))
    } else {
        Dismissal::Never
    };
    popup_impl(
        PopupPosition::At(placed(anchor, offset)),
        dismissal,
        Rc::new(content),
    );
}

fn popup_impl(position: PopupPosition, dismissal: Dismissal, content: Rc<dyn Fn()>) {
    // A popup whose node becomes a window root, or moves into a window or
    // out of one, changes host: it takes an id of the new host and leaves
    // the old one.
    let registry = local_popup_registry().current();
    let id = cranpose_core::rememberKeyed(registry.clone(), PopupRegistry::allocate_id);

    let locals = with_current_composer(cranpose_core::Composer::capture_composition_context);
    let sync_registry = registry.clone();
    let sync_content = Rc::clone(&content);
    SideEffect(move || {
        sync_registry.upsert(
            id,
            position,
            Rc::clone(&sync_content),
            dismissal.clone(),
            locals.clone(),
        );
    });

    let dispose_registry = registry.clone();
    cranpose_core::DisposableEffect(registry, move |scope| {
        let dispose_registry = dispose_registry.clone();
        scope.on_dispose(move || dispose_registry.remove(id))
    });
}

#[cfg(test)]
#[path = "tests/popup_tests.rs"]
mod tests;
