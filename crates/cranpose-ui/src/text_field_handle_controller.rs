//! What a text field publishes for its selection handles: where the field
//! is, whether its handles show, and the gesture and text state they share.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{MutableState, mutableStateOf};
use cranpose_foundation::text::TextFieldState;
use cranpose_ui_graphics::{Point, ProjectiveTransform, Rect, WindowCoordinates};

use crate::{
    finger_taps::FingerTaps,
    text_field_modifier_node::{PointerPressTrack, TextFieldRefs},
    text_field_presentation::{FieldPresentation, PresentationCache},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextFieldHandleMetrics {
    pub focused: bool,
    pub direct_manipulation: bool,
    /// Maps the field's local coordinates to its window.
    pub local_to_window: ProjectiveTransform,
    pub padding_left: f32,
    pub padding_top: f32,
    pub scroll_offset: f32,
    pub line_height: f32,
    pub glyph_box: (f32, f32),
    pub wrap_width: Option<f32>,
}

#[derive(Clone)]
pub struct TextFieldHandleController {
    inner: Rc<TextFieldHandleControllerInner>,
}

impl PartialEq for TextFieldHandleController {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

struct TextFieldHandleControllerInner {
    metrics: Cell<Option<TextFieldHandleMetrics>>,
    activation: MutableState<u64>,
    geometry: MutableState<u64>,
    gesture_claim: RefCell<Option<Rc<Cell<bool>>>>,
    press_track: Cell<Option<MutableState<Option<PointerPressTrack>>>>,
    presentation: RefCell<Option<Rc<PresentationCache>>>,
    window: RefCell<Option<Rc<Cell<WindowCoordinates>>>>,
    focused: RefCell<Option<Rc<RefCell<bool>>>>,
    finger_taps: RefCell<Option<Rc<FingerTaps>>>,
}

impl TextFieldHandleController {
    pub fn new() -> Self {
        Self {
            inner: Rc::new(TextFieldHandleControllerInner {
                metrics: Cell::new(None),
                activation: mutableStateOf(0u64),
                geometry: mutableStateOf(0u64),
                gesture_claim: RefCell::new(None),
                press_track: Cell::new(None),
                presentation: RefCell::new(None),
                window: RefCell::new(None),
                focused: RefCell::new(None),
                finger_taps: RefCell::new(None),
            }),
        }
    }

    pub(crate) fn publish(&self, metrics: TextFieldHandleMetrics) {
        let previous = self.inner.metrics.replace(Some(metrics));
        if previous == Some(metrics) {
            return;
        }
        let was_live = previous.map(|metrics| (metrics.focused, metrics.direct_manipulation));
        if was_live != Some((metrics.focused, metrics.direct_manipulation)) {
            self.bump(&self.inner.activation);
        }
        self.bump(&self.inner.geometry);
    }

    fn bump(&self, revision: &MutableState<u64>) {
        revision.update(|value| *value = value.wrapping_add(1));
    }

    /// The field's current handle metrics, subscribing the caller to whether
    /// the handles are live -- to [`TextFieldHandleMetrics::focused`] and
    /// [`TextFieldHandleMetrics::direct_manipulation`], and to nothing else.
    ///
    /// The rest of the metrics describe where the field sits, and a field
    /// moves for reasons that have nothing to do with its handles: a list
    /// scrolling under it, a bounce settling, a layout shifting by a
    /// fraction of a pixel. A caller that only wants to know whether to emit
    /// handles must not be recomposed by any of that, so geometry is not part
    /// of this subscription. Use [`Self::live_metrics`] once the handles are
    /// live and their position has to follow the field, and
    /// [`Self::metrics_now`] outside composition.
    pub fn metrics(&self) -> Option<TextFieldHandleMetrics> {
        let _ = self.inner.activation.value();
        self.inner.metrics.get()
    }

    /// The field's current handle metrics, subscribing the caller to the
    /// field's position as well.
    ///
    /// For a caller that places something at the caret and has to keep it
    /// there while the field moves. Reach for it only past a
    /// [`TextFieldHandleMetrics::focused`] check, because every caller that
    /// holds this subscription recomposes whenever the field moves at all.
    pub fn live_metrics(&self) -> Option<TextFieldHandleMetrics> {
        let _ = self.inner.geometry.value();
        self.inner.metrics.get()
    }

    /// The field's current handle metrics, subscribing the caller to nothing.
    ///
    /// For gesture callbacks and effects, which run after composition and want
    /// the position as it is now rather than as it was when their scope last
    /// composed.
    pub fn metrics_now(&self) -> Option<TextFieldHandleMetrics> {
        self.inner.metrics.get()
    }

    pub(crate) fn adopt_gesture_claim(&self, claim: &Rc<Cell<bool>>) {
        adopt(&self.inner.gesture_claim, claim);
    }

    pub(crate) fn adopt_press_track(&self, press_track: MutableState<Option<PointerPressTrack>>) {
        if self.inner.press_track.get() != Some(press_track) {
            self.inner.press_track.set(Some(press_track));
            self.bump(&self.inner.activation);
        }
    }

    // Shares the field's text as shown, where the scene places the field in
    // the window, whether the field holds the focus, and the taps on it.
    pub(crate) fn adopt_refs(&self, refs: &TextFieldRefs) {
        adopt(&self.inner.presentation, &refs.presentation);
        adopt(&self.inner.window, &refs.window);
        adopt(&self.inner.finger_taps, &refs.finger_taps);
        adopt(&self.inner.focused, &refs.is_focused);
    }

    // Whether the field holds the focus now. The metrics say so only from
    // the field's next draw on.
    pub(crate) fn field_holds_focus(&self) -> bool {
        let focused = self.inner.focused.borrow();
        focused.as_ref().is_some_and(|focused| *focused.borrow())
    }

    // What an entry of the field's menu does: `action`, which acts on the
    // field that holds the focus, and closes the menu that `open` shows. The
    // menu shows until the frame after its field lost the focus: a press on it
    // before that frame would reach another field.
    pub(crate) fn menu_action(
        &self,
        open: MutableState<bool>,
        action: fn(),
    ) -> impl Fn() + 'static {
        let controller = self.clone();
        move || {
            if controller.field_holds_focus() {
                action();
                open.set(false);
            }
        }
    }

    // Maps the field's coordinates to the window as the scene last placed
    // the field: in a scene update, where that update placed it.
    pub(crate) fn local_to_window_now(&self) -> Option<ProjectiveTransform> {
        let window = self.inner.window.borrow();
        window.as_ref().map(|window| window.get().local_to_window)
    }

    // Whether the window point `at` falls where the field shows as the scene
    // last placed it: inside the field and the clips of its ancestors. A
    // field the scene has not placed yet shows everywhere. The slack keeps
    // the bottom of the last line, which sits on the field's edge, inside.
    pub(crate) fn shows_window_point(&self, at: Point) -> bool {
        const SLACK: f32 = 1.0;
        let window = self.inner.window.borrow();
        let Some(window) = window.as_ref() else {
            return true;
        };
        window.get().visible_bounds().is_some_and(|visible| {
            Rect {
                x: visible.x - SLACK,
                y: visible.y - SLACK,
                width: visible.width + 2.0 * SLACK,
                height: visible.height + 2.0 * SLACK,
            }
            .contains(at.x, at.y)
        })
    }

    /// The field's text as shown, from the field's own cache once its node
    /// exists.
    pub(crate) fn presentation(&self, state: TextFieldState) -> Rc<FieldPresentation> {
        let cache = self.inner.presentation.borrow().clone();
        cache.unwrap_or_default().get(state)
    }

    pub fn press(&self) -> Option<PointerPressTrack> {
        self.inner.press_track.get().and_then(|state| state.get())
    }

    // How many taps of a finger the field has taken.
    pub(crate) fn finger_taps(&self) -> u32 {
        let taps = self.inner.finger_taps.borrow();
        taps.as_ref().map_or(0, |taps| taps.count())
    }

    pub fn claim_gesture(&self) {
        if let Some(claim) = self.inner.gesture_claim.borrow().as_ref() {
            claim.set(true);
        }
    }

    pub fn gesture_claimed(&self) -> bool {
        self.inner
            .gesture_claim
            .borrow()
            .as_ref()
            .is_some_and(|claim| claim.get())
    }
}

impl Default for TextFieldHandleController {
    fn default() -> Self {
        Self::new()
    }
}

// Holds `value` in `slot` unless the slot holds it already.
fn adopt<T>(slot: &RefCell<Option<Rc<T>>>, value: &Rc<T>) {
    let mut slot = slot.borrow_mut();
    if !slot.as_ref().is_some_and(|held| Rc::ptr_eq(held, value)) {
        *slot = Some(Rc::clone(value));
    }
}
