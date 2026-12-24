use std::rc::Rc;

use cranpose_core::rememberMutableStateOf;
use cranpose_macros::composable;
use cranpose_ui::{
    Modifier,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{GraphicsLayer, Rect, Size};

use super::{
    menu_gesture::{LiquidMenuGesture, rememberLiquidMenuGesture},
    menu_item::{LiquidMenuScope, collect_entries},
    menu_placement::{LiquidMenuOrder, LiquidMenuPlacement, MenuArea, MenuPlacement},
    menu_surface::{MenuSurface, OpenMenu},
    menu_trigger::{LiquidMenuAbsorbedSource, menu_trigger_visibility},
};

const MENU_WIDTH: f32 = 250.0;

/// Visual configuration for an anchored liquid dropdown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiquidDropdownMenuSpec {
    /// The layout of the menu.
    pub menu: LiquidMenuSpec,
    /// The glass controls beside the anchor that the opening menu absorbs.
    pub absorbed: Vec<LiquidMenuAbsorbedSource>,
}

impl LiquidDropdownMenuSpec {
    /// Returns the spec with `menu` as the layout of the menu.
    pub fn menu(mut self, menu: LiquidMenuSpec) -> Self {
        self.menu = menu;
        self
    }

    /// Returns the spec with `absorbed` as the controls that the opening menu absorbs.
    pub fn absorbed(mut self, absorbed: Vec<LiquidMenuAbsorbedSource>) -> Self {
        self.absorbed = absorbed;
        self
    }
}

/// Layout parameters for a [`LiquidMenu`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidMenuSpec {
    /// Settled card width in dp (the reference menus vary: the App Store
    /// List/Grid menu is 250, the sort/filter menu ~66% of screen width).
    pub width: f32,
    /// Where the menu stands against its anchor.
    pub placement: LiquidMenuPlacement,
    /// The order of the rows of a menu over its anchor.
    pub order: LiquidMenuOrder,
}

impl Default for LiquidMenuSpec {
    fn default() -> Self {
        Self::new(MENU_WIDTH)
    }
}

impl LiquidMenuSpec {
    /// Creates a spec for a menu `width` dp wide. A width below 120 becomes 120, and a nonfinite
    /// width becomes the default of 250.
    pub fn new(width: f32) -> Self {
        Self {
            width: if width.is_finite() {
                width.max(120.0)
            } else {
                MENU_WIDTH
            },
            placement: LiquidMenuPlacement::OverAnchor,
            order: LiquidMenuOrder::Priority,
        }
    }

    /// Returns the spec with the menu standing at `placement`.
    pub fn placement(mut self, placement: LiquidMenuPlacement) -> Self {
        self.placement = placement;
        self
    }

    /// Returns the spec with the rows in `order`.
    pub fn order(mut self, order: LiquidMenuOrder) -> Self {
        self.order = order;
        self
    }

    // Where a menu of this spec and `height` stands against `anchor` in
    // `area`.
    pub(super) fn place(self, anchor: Rect, area: Option<MenuArea>, height: f32) -> MenuPlacement {
        let size = Size::new(self.width, height);
        self.placement.place(anchor, area, self.order, size)
    }
}

/// A glass popup menu anchored to `anchor` (window coordinates of the button
/// that opened it). `absorbed` contains adjacent glass controls whose combined
/// source volume and foreground feed the opening droplet. While `expanded`,
/// taps outside dismiss via `on_dismiss`; a tap on a row runs that row's own
/// action and then dismisses, unless the row keeps the menu open.
///
/// ```rust,ignore
/// LiquidMenu(expanded, anchor, spec, Vec::new(), gesture, on_dismiss, |scope| {
///     scope.header("Show");
///     scope.item(LiquidMenuItem::new("List").checked(!grid), move || grid_state.set(false));
///     scope.item(LiquidMenuItem::new("Grid").checked(grid), move || grid_state.set(true));
/// });
/// ```
///
/// Layout follows the iOS menu: an optional leading checkmark column (present
/// on every row once any item is checkable, so labels align), then the icon
/// column, then the label. Sections split with full-width hairlines; headers
/// are gray non-interactive rows.
#[composable]
pub fn LiquidMenu(
    expanded: bool,
    anchor: Rect,
    spec: LiquidMenuSpec,
    absorbed: Vec<LiquidMenuAbsorbedSource>,
    gesture: LiquidMenuGesture,
    on_dismiss: impl Fn() + 'static,
    content: impl FnOnce(&LiquidMenuScope),
) {
    // Only this shell is generic, so every call site shares the surface.
    MenuSurface(OpenMenu {
        expanded,
        anchor,
        spec,
        absorbed,
        gesture,
        items: Rc::new(collect_entries(content)),
        on_dismiss: Rc::new(on_dismiss),
    });
}

/// Renders an anchor and positions a [`LiquidMenu`] from the anchor's measured
/// window rectangle, without application-owned coordinate calculations.
#[composable]
pub fn LiquidDropdownMenu<A>(
    modifier: Modifier,
    expanded: bool,
    spec: LiquidDropdownMenuSpec,
    on_dismiss: impl Fn() + 'static,
    anchor_content: A,
    content: impl Fn(&LiquidMenuScope) + 'static,
) where
    A: FnMut() + 'static,
{
    let anchor = rememberMutableStateOf(|| Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    });
    let gesture = rememberLiquidMenuGesture();
    let trigger_visual = menu_trigger_visibility(expanded);
    Box(
        modifier
            .report_window_rect_state(anchor)
            .graphics_layer(move || GraphicsLayer {
                alpha: trigger_visual.get(),
                ..Default::default()
            }),
        BoxSpec::default(),
        anchor_content,
    );
    LiquidMenu(
        expanded,
        anchor.get(),
        spec.menu,
        spec.absorbed,
        gesture,
        on_dismiss,
        content,
    );
}
