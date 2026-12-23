//! The state of a bottom sheet: where it rests, how large it is there and
//! what moves it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_animation::{Animatable, AnimationSpec, AnimationType, Easing};
use cranpose_core::{
    OwnedMutableState, RuntimeHandle, internal::FrameCallbackRegistration, with_current_composer,
};
use cranpose_macros::composable;
use cranpose_ui::{
    Axis, Constraints, GraphicsLayer, LayoutModifierMeasureResult, Measurable,
    NestedScrollConnection, NestedScrollSource, Size,
};
use cranpose_ui_graphics::TransformOrigin;

// How long the sheet takes to open or close, as Compose's sheet does.
const MOTION_MS: u64 = 300;
// A release faster than this, in dp per second, opens or closes the sheet
// wherever it is.
const FLING_VELOCITY: f32 = 800.0;
// How close to a rest the sheet counts as there.
const GONE: f32 = 0.01;
// The least space a sheet as tall as the window leaves above it. Native's
// touches the status bar, which a desktop window lacks.
const TOP_GAP: f32 = 24.0;
pub(super) const MAX_WIDTH: f32 = 640.0;
// The height of the partly open sheet above the bottom inset, as a share of
// the window: 435.7 of 874 points.
const MEDIUM_SHARE: f32 = 0.4985;
// The space around a floating sheet, which the whole sheet shrinks for.
const FLOAT_GAP: f32 = 8.0;

fn sheet_motion() -> AnimationType {
    AnimationType::Tween(AnimationSpec::tween(MOTION_MS, Easing::FastOutSlowInEasing))
}

/// Opens, moves and closes one [`LiquidModalBottomSheet`](super::LiquidModalBottomSheet).
///
/// Compose's `SheetState`, from [`rememberLiquidSheetState`].
#[derive(Clone)]
pub struct LiquidSheetState(pub(super) Rc<Sheet>);

impl PartialEq for LiquidSheetState {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl LiquidSheetState {
    /// Slides the sheet out of the window, then calls its `on_dismiss`.
    /// A Done button in the sheet closes it this way.
    pub fn hide(&self) {
        self.0.hide();
    }

    /// Opens the sheet to its full height.
    pub fn expand(&self) {
        self.0.settle_to(1.0);
    }

    /// Lowers the sheet to half the window, when its content is taller than
    /// that and the state does not skip the partly open sheet. Answers
    /// whether it could.
    pub fn partial_expand(&self) -> bool {
        self.0
            .partial()
            .map(|partial| self.0.settle_to(partial))
            .is_some()
    }

    /// Whether the sheet is at, or on its way to, its full height. A
    /// composable that reads it recomposes when that changes.
    pub fn is_expanded(&self) -> bool {
        self.0.expanded.get()
    }
}

/// Remembers the state of one sheet. A sheet whose content is taller than
/// half the window opens to half the window, and a drag opens it fully,
/// unless `skip_partially_expanded` is set. Compose's
/// `rememberModalBottomSheetState(skipPartiallyExpanded)`.
#[composable]
pub fn rememberLiquidSheetState(skip_partially_expanded: bool) -> LiquidSheetState {
    with_current_composer(|composer| {
        let runtime = composer.runtime_handle();
        composer
            .remember(move || {
                LiquidSheetState(Rc::new(Sheet::new(runtime, skip_partially_expanded)))
            })
            .with(Clone::clone)
    })
}

// What the sheet's size depends on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct SheetWindow {
    // The sheet's width before it shrinks to float.
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) top_inset: f32,
    pub(super) bottom_inset: f32,
}

impl SheetWindow {
    // The height a sheet covers when it reaches the top.
    fn largest(self) -> f32 {
        (self.height - self.top_inset.max(TOP_GAP)).max(0.0)
    }

    // The height a partly open sheet covers.
    fn medium(self) -> f32 {
        self.floating(self.height * MEDIUM_SHARE + self.bottom_inset)
    }

    // The height covered by a floating sheet laid out `height` tall.
    fn floating(self, height: f32) -> f32 {
        FLOAT_GAP + height * self.scale(0.0)
    }

    // How far a sheet that covers `covered` is on its way from a floating
    // card, `0.0`, to one attached to the window's edges, `1.0`.
    fn attachment(self, covered: f32) -> f32 {
        let (medium, largest) = (self.medium(), self.largest());
        ((covered - medium) / (largest - medium).max(1.0)).clamp(0.0, 1.0)
    }

    // The size of the sheet over its size in the layout.
    fn scale(self, attachment: f32) -> f32 {
        1.0 - (1.0 - attachment) * FLOAT_GAP * 2.0 / self.width.max(FLOAT_GAP * 4.0)
    }
}

pub(super) struct Sheet {
    runtime: RuntimeHandle,
    // How far the sheet is in the window: `0.0` below it, `1.0` at its full
    // height.
    shown: RefCell<Animatable<f32>>,
    // The window of the last composition. The layout reads it, so another
    // window measures the sheet again.
    window: OwnedMutableState<SheetWindow>,
    // The height the fully open sheet covers, once a layout measured its
    // content in this window.
    full: OwnedMutableState<Option<f32>>,
    pub(super) skip_partial: bool,
    // Whether the sheet rests, or goes, at its full height.
    pub(super) expanded: OwnedMutableState<bool>,
    // The current drag moved the sheet.
    dragged: Cell<bool>,
    // How far a sheet on its way out was open. It slides out at that size.
    hiding: Cell<Option<f32>>,
    pub(super) on_dismiss: RefCell<Rc<dyn Fn()>>,
    // Waits for the first layout, or for the end of the slide out.
    watcher: RefCell<Option<FrameCallbackRegistration>>,
}

impl Sheet {
    fn new(runtime: RuntimeHandle, skip_partial: bool) -> Self {
        Self {
            shown: RefCell::new(Animatable::new(0.0, runtime.clone())),
            expanded: OwnedMutableState::with_runtime_structural_eq(false, runtime.clone()),
            window: OwnedMutableState::with_runtime_structural_eq(
                SheetWindow::default(),
                runtime.clone(),
            ),
            full: OwnedMutableState::with_runtime_structural_eq(None, runtime.clone()),
            runtime,
            skip_partial,
            dragged: Cell::new(false),
            hiding: Cell::new(None),
            on_dismiss: RefCell::new(Rc::new(|| {})),
            watcher: RefCell::new(None),
        }
    }

    pub(super) fn shown(&self) -> f32 {
        self.shown.borrow().state().value()
    }

    // How dark the scrim is: whole at the lowest rest already.
    pub(super) fn dimming(&self) -> f32 {
        (self.shown() / self.lowest()).min(1.0)
    }

    // Where the partly open sheet rests, when the sheet is taller than that.
    pub(super) fn partial(&self) -> Option<f32> {
        let full = self.full.get().filter(|_| !self.skip_partial)?;
        let medium = self.window.get().medium();
        (full > medium + GONE).then(|| medium / full)
    }

    // The lowest rest of the open sheet. Below it the sheet slides, above
    // it the sheet grows.
    fn lowest(&self) -> f32 {
        self.hiding.get().or_else(|| self.partial()).unwrap_or(1.0)
    }

    // How far the sheet is open, or its lowest rest while it slides below.
    pub(super) fn raised(&self) -> f32 {
        self.shown().max(self.lowest())
    }

    // How far a sheet open to `raised` is on its way from a floating card,
    // `0.0`, to one attached to the window's edges, `1.0`. A sheet that ends
    // below the largest height floats everywhere.
    pub(super) fn attachment(&self, raised: f32) -> f32 {
        let window = self.window.get();
        let full = self.full.get().unwrap_or_else(|| window.largest());
        if full < window.largest() {
            0.0
        } else if self.skip_partial {
            1.0
        } else {
            window.attachment(raised * full)
        }
    }

    // Takes the window of a composition, for which the next layout measures
    // the sheet's full height again.
    pub(super) fn enter(self: &Rc<Self>, window: SheetWindow) {
        if self.window.get_non_reactive() == window {
            return;
        }
        self.window.set(window);
        let measured = self.full.get_non_reactive().is_some();
        self.full.set(None);
        if measured && self.hiding.get().is_none() {
            self.open();
        }
    }

    // Lays the content out at the height that the sheet has when it is open to
    // `raised`. A fully open sheet, or one that no layout measured in this
    // window, takes the height of its content.
    pub(super) fn measure(
        &self,
        raised: f32,
        content: &dyn Measurable,
        constraints: Constraints,
    ) -> LayoutModifierMeasureResult {
        let window = self.window.get();
        let width = constraints.max_width.min(MAX_WIDTH);
        let measure = |min_height, max_height| {
            let height = content
                .measure(Constraints {
                    min_width: width,
                    max_width: width,
                    min_height,
                    max_height,
                })
                .height();
            LayoutModifierMeasureResult::new(Size::new(width, height), 0.0, 0.0)
        };
        let largest = window.largest();
        let (full, raised) = match self.full.get_non_reactive() {
            Some(full) if raised < 1.0 => (full, raised),
            _ => {
                let natural = measure(0.0, largest);
                let full = if natural.size.height < largest {
                    window.floating(natural.size.height)
                } else {
                    largest
                };
                self.full.set(Some(full));
                if raised >= 1.0 || self.lowest() >= 1.0 {
                    return natural;
                }
                (full, self.lowest())
            }
        };
        let attachment = self.attachment(raised);
        let height = (raised * full - FLOAT_GAP * (1.0 - attachment)) / window.scale(attachment);
        // The layout places the sheet on whole points, so a part of a point in
        // its height would lift it off its gap at the bottom.
        let height = height.round();
        measure(height, height)
    }

    // Shrinks a floating sheet, and lowers one that is not in the window
    // whole.
    pub(super) fn layer(&self) -> GraphicsLayer {
        let window = self.window.get();
        let Some(full) = self.full.get() else {
            return GraphicsLayer {
                translation_y: window.height,
                ..GraphicsLayer::default()
            };
        };
        let attachment = self.attachment(self.raised());
        let below = (self.lowest() - self.shown()).max(0.0) * full;
        GraphicsLayer {
            scale: window.scale(attachment),
            transform_origin: TransformOrigin::new(0.5, 1.0),
            translation_y: below - FLOAT_GAP * (1.0 - attachment),
            ..GraphicsLayer::default()
        }
    }

    // Slides the sheet to `shown` of its height.
    pub(super) fn settle_to(&self, shown: f32) {
        self.hiding.set(None);
        self.expanded.set(shown >= 1.0);
        self.shown.borrow_mut().animateTo(shown, sheet_motion());
    }

    // Opens the sheet partly, or fully when it is short, once its first
    // layout gives its height. A sheet that was fully open stays so.
    pub(super) fn open(self: &Rc<Self>) {
        self.hiding.set(None);
        if self.full.get_non_reactive().is_some() {
            let expanded = self.expanded.get_non_reactive();
            self.settle_to(if expanded { 1.0 } else { self.lowest() });
            return;
        }
        let weak = Rc::downgrade(self);
        let registration = self.runtime.frame_clock().with_frame_nanos(move |_| {
            if let Some(sheet) = weak.upgrade() {
                sheet.watcher.borrow_mut().take();
                sheet.open();
            }
        });
        *self.watcher.borrow_mut() = Some(registration);
    }

    // Puts the sheet back below the window, for the next time it opens.
    pub(super) fn reset(&self) {
        self.watcher.borrow_mut().take();
        self.hiding.set(None);
        self.dragged.set(false);
        self.expanded.set(false);
        self.full.set(None);
        self.shown.borrow_mut().snapTo(0.0);
    }

    // Moves the sheet down by `delta`, up when it is negative, within the
    // window; returns how far it moved. Both lengths are those inside the
    // sheet, which the pointer crosses faster while the sheet is shrunk.
    fn drag_by(&self, delta: f32) -> f32 {
        let Some(height) = self.full.get().filter(|_| self.hiding.get().is_none()) else {
            return 0.0;
        };
        let scale = self.window.get().scale(self.attachment(self.raised()));
        let lowered = (1.0 - self.shown()) * height;
        let moved = (lowered + delta * scale).clamp(0.0, height) - lowered;
        if moved != 0.0 {
            self.dragged.set(true);
            self.shown
                .borrow_mut()
                .snapTo(1.0 - (lowered + moved) / height);
        }
        moved / scale
    }

    // Brings a released sheet to rest: a fast release goes to the next
    // rest the way it went, a slow one to the nearest, and a rest below the
    // lowest open one closes the sheet. Returns whether the drag moved the
    // sheet.
    fn release(self: &Rc<Self>, velocity: f32) -> bool {
        if !self.dragged.replace(false) {
            return false;
        }
        let shown = self.shown();
        let partial = self.partial();
        let rest = if velocity > FLING_VELOCITY {
            partial.filter(|partial| shown > partial + GONE)
        } else if velocity < -FLING_VELOCITY {
            Some(1.0)
        } else {
            [Some(0.0), partial, Some(1.0)]
                .into_iter()
                .flatten()
                .min_by(|a, b| (a - shown).abs().total_cmp(&(b - shown).abs()))
                .filter(|rest| *rest > 0.0)
        };
        match rest {
            Some(rest) => self.settle_to(rest),
            None => self.hide(),
        }
        true
    }

    pub(super) fn hide(self: &Rc<Self>) {
        if self.hiding.get().is_some() {
            return;
        }
        self.hiding.set(Some(self.raised()));
        self.expanded.set(false);
        self.shown.borrow_mut().animateTo(0.0, sheet_motion());
        watch_hidden(self);
    }
}

// Calls `on_dismiss` on the frame the sheet has left the window.
fn watch_hidden(sheet: &Rc<Sheet>) {
    let weak = Rc::downgrade(sheet);
    let registration = sheet.runtime.frame_clock().with_frame_nanos(move |_| {
        let Some(sheet) = weak.upgrade() else {
            return;
        };
        sheet.watcher.borrow_mut().take();
        if sheet.hiding.get().is_none() {
            return;
        }
        if sheet.shown.borrow().is_running() {
            watch_hidden(&sheet);
            return;
        }
        let on_dismiss = Rc::clone(&sheet.on_dismiss.borrow());
        on_dismiss();
    });
    *sheet.watcher.borrow_mut() = Some(registration);
}

// A list in the sheet scrolls as long as it can; what it leaves of a
// downward drag at its top lowers the sheet, and an upward drag first
// raises a lowered sheet.
pub(super) struct SheetConnection(pub(super) Rc<Sheet>);

impl NestedScrollConnection for SheetConnection {
    fn on_pre_scroll(&self, axis: Axis, available: f32, source: NestedScrollSource) -> f32 {
        if axis != Axis::Vertical || source != NestedScrollSource::Drag || available >= 0.0 {
            return 0.0;
        }
        self.0.drag_by(available)
    }

    fn on_post_scroll(
        &self,
        axis: Axis,
        _consumed: f32,
        available: f32,
        source: NestedScrollSource,
    ) -> f32 {
        if axis != Axis::Vertical || source != NestedScrollSource::Drag || available <= 0.0 {
            return 0.0;
        }
        self.0.drag_by(available)
    }

    fn on_pre_fling(&self, axis: Axis, velocity: f32) -> f32 {
        if axis == Axis::Vertical && self.0.release(velocity) {
            velocity
        } else {
            0.0
        }
    }
}
