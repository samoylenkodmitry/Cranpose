//! The floating text edit menu: a liquid-glass capsule of actions above the
//! selection / caret, matched against the reference recording
//! (`example/target/text-selection/`).
//!
//! Geometry and material (all measured): a 44 dp glass capsule — weak
//! backdrop blur (content behind stays readable through the body), a whisper
//! of dark tint, a top rim highlight — holding white ~15 sp labels separated
//! by 1 dp hairlines (17 dp tall, centered). When the actions don't fit the
//! window, the overflow lives behind a trailing chevron `›` sitting in a
//! lighter glass disc that fills the capsule's end cap (pressing it flashes
//! the disc white and pages the items).
//!
//! Where the system has an edit menu for the same text, the last item is three
//! dots that open it.
//!
//! Placement: centered over the selection, clamped to a 20 dp screen margin;
//! the capsule's bottom rides 15 dp above the selection's first line.
//!
//! Motion (from the 120 fps reference): the menu dissolves in ~70 ms the
//! moment a handle drag starts, and rematerializes in place ~250 ms after
//! release with a ~140 ms fade (no scale, no slide).

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

use cranpose_animation::{Animatable, AnimationSpec, AnimationType, Easing};
use cranpose_core::{
    DisposableEffect, MutableState, mutableStateOf, remember, with_current_composer,
};
use cranpose_foundation::{PointerEventKind, SemanticsCustomAction, SemanticsWidgetRole};
use cranpose_ui_graphics::{
    Brush, CornerRadii, DrawScope, GraphicsLayer, LayerShape, Point, Rect, RoundedCornerShape,
    Size, liquid_menu_glass_effect,
};

use crate::{
    PointerInputScope, UiString, composable,
    modifier::{Color, Modifier},
    selection_press::{keep_selection, keeps_selection},
    text::{AnnotatedString, TextStyle, TextUnit, measure_text},
    text_menu_session::dismiss_text_menu,
    widgets::{
        BackdropInk, Row, RowSpec, Text,
        box_widget::{Box, BoxSpec},
        popup::{Popup, PopupBesideFocus, local_popup_viewport},
        popup_placement::{
            AnchorPlacement, PopupArea, PopupCandidate, PopupClamp, PopupCrossAlign,
            place_beside_anchor,
        },
        text_menu_keys::{MenuKeys, marked_under_mouse},
    },
};

/// Capsule height (dp) — the measured 133 px @3x.
pub const MENU_HEIGHT: f32 = 44.0;
/// Minimum gap between the capsule and the window edges.
const MENU_SCREEN_MARGIN: f32 = 20.0;
/// Gap between the capsule bottom and the selection's first line top.
const MENU_GAP_ABOVE_LINE: f32 = 15.0;
/// Horizontal padding on each side of an item label.
const ITEM_PADDING: f32 = 20.0;
/// Hairline separator between labels: 1×17 dp.
const SEPARATOR_WIDTH: f32 = 1.0;
const SEPARATOR_HEIGHT: f32 = 17.0;
const MENU_FONT_SP: f32 = 15.0;
// The pill under the item that the keyboard or the mouse stands on.
const MARK_INSET: f32 = 4.0;
// The dots of the item that opens the system's menu, and their distance.
const DOT_RADIUS: f32 = 1.75;
const DOT_STEP: f32 = 6.5;

/// Whether the surface under floating glass is light, for a renderer without
/// shaders. Any other renderer takes the ink of the text menu from what lies
/// behind the menu, whatever the theme is. `LiquidTheme` provides it from its
/// scheme. Without a theme it is `false`, a dark surface.
pub fn local_on_light_surface() -> cranpose_core::CompositionLocal<bool> {
    crate::environment_locals::cached_local(
        |locals| &locals.on_light_surface,
        || cranpose_core::compositionLocalOf(|| false),
    )
}

/// Label ink: near-white over a dark surface, near-black over a light one.
fn menu_fg(on_light: bool) -> Color {
    if on_light {
        Color(0.08, 0.08, 0.10, 1.0)
    } else {
        Color(0.96, 0.96, 0.98, 1.0)
    }
}

// The ink of `on_light` at `coverage`, for the hairlines and the disc.
fn faint_ink(on_light: bool, coverage: f32) -> Color {
    menu_fg(on_light).with_alpha(coverage)
}

const SEPARATOR_COVERAGE: f32 = 0.10;
const DISC_COVERAGE: f32 = 0.16;
const DISC_PRESSED_COVERAGE: f32 = 0.45;

/// Backdrop blur behind the capsule, dp.
/// The materialize smudge radius; the effect resolves it to ~a fifth as the
/// menu sharpens (the settled reference pill keeps backdrop text readable).
const MENU_BLUR_DP: f32 = 15.0;

/// Motion (measured): ~70 ms dissolve, ~140 ms materialize arriving ~250 ms
/// after the release.
const MENU_DISSOLVE_MS: u64 = 70;
const MENU_MATERIALIZE_MS: u64 = 140;
const MENU_RETURN_DELAY_MS: u64 = 250;

fn menu_text_style(on_light: bool) -> TextStyle {
    let mut style = TextStyle::default();
    style.span_style.color = Some(menu_fg(on_light));
    style.span_style.font_size = TextUnit::Sp(MENU_FONT_SP);
    style
}

// What an item shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemFace {
    Label,
    // Three dots, which a reader calls by the label.
    Dots,
}

/// One tappable action.
#[derive(Clone)]
pub struct TextMenuItem {
    /// Text shown on the item.
    pub label: String,
    /// Runs when the user taps the item.
    pub action: Rc<dyn Fn()>,
    face: ItemFace,
}

impl TextMenuItem {
    /// Creates an item that shows `label` and runs `action` when tapped.
    pub fn new(label: impl Into<String>, action: impl Fn() + 'static) -> Self {
        Self {
            label: label.into(),
            action: Rc::new(action),
            face: ItemFace::Label,
        }
    }

    // The item that opens the system's menu by `open`.
    pub(super) fn system_menu(open: impl Fn() + 'static) -> Self {
        Self {
            face: ItemFace::Dots,
            ..Self::new(UiString::SystemMenu.resolve(), open)
        }
    }
}

impl PartialEq for TextMenuItem {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label && Rc::ptr_eq(&self.action, &other.action)
    }
}

impl std::fmt::Debug for TextMenuItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextMenuItem")
            .field("label", &self.label)
            .finish()
    }
}

// The tap gesture of a menu button: a press on the button and its lift run
// `action`. Every event is consumed, so the gesture never falls through to the
// text field beneath the overlay. The label is the key, so recomposition keeps
// the running gesture task.
pub(crate) fn menu_item_pointer_input(label: &str, action: Rc<dyn Fn()>) -> Modifier {
    let key = label.to_string();
    Modifier::empty().pointer_input(key, move |scope: PointerInputScope| {
        let action = Rc::clone(&action);
        async move {
            scope
                .await_pointer_event_scope(|await_scope| async move {
                    let mut pressed = false;
                    loop {
                        let event = await_scope.await_pointer_event().await;
                        match event.kind {
                            PointerEventKind::Down => {
                                keep_selection();
                                pressed = true;
                                event.consume();
                            }
                            PointerEventKind::Move => {
                                event.consume();
                            }
                            PointerEventKind::Up => {
                                if pressed {
                                    action();
                                }
                                pressed = false;
                                event.consume();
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

// Announces a button that a reader runs by `action`.
fn read_as_button(action: Rc<dyn Fn()>) -> Modifier {
    let action = SemanticsCustomAction::new("", move || action());
    Modifier::empty().stable_semantics(move |config| {
        config.role = Some(SemanticsWidgetRole::Button);
        config.is_clickable = true;
        config.on_click = Some(action.clone());
    })
}

// The disc is white while it is held, and turns a menu of `pages` pages as the
// pointer lifts.
fn disc_pointer_input(state: MenuState, pages: usize) -> Modifier {
    Modifier::empty().pointer_input(pages, move |scope: PointerInputScope| async move {
        scope
            .await_pointer_event_scope(|await_scope| async move {
                loop {
                    let event = await_scope.await_pointer_event().await;
                    match event.kind {
                        PointerEventKind::Down => {
                            keep_selection();
                            state.disc_pressed.set(true);
                        }
                        PointerEventKind::Up => {
                            if state.disc_pressed.get() {
                                state.turn(pages);
                            }
                            state.disc_pressed.set(false);
                        }
                        PointerEventKind::Cancel => state.disc_pressed.set(false),
                        PointerEventKind::Move => {}
                        _ => continue,
                    }
                    event.consume();
                }
            })
            .await;
    })
}

// The width of the cell of `item`: a label and its padding, or the capsule's
// end cap for the dots.
fn item_width(item: &TextMenuItem, style: &TextStyle) -> f32 {
    match item.face {
        ItemFace::Label => {
            let label = AnnotatedString::from(item.label.as_str());
            measure_text(&label, style).width + 2.0 * ITEM_PADDING
        }
        ItemFace::Dots => MENU_HEIGHT,
    }
}

/// Splits `items` into pages that fit `max_width`, appending the chevron
/// disc's width to any page that is followed by more items. Every page holds
/// at least one item.
fn paginate(items: &[TextMenuItem], style: &TextStyle, max_width: f32) -> Vec<Range<usize>> {
    let widths: Vec<f32> = items.iter().map(|item| item_width(item, style)).collect();
    let total: f32 =
        widths.iter().sum::<f32>() + SEPARATOR_WIDTH * items.len().saturating_sub(1) as f32;
    if total <= max_width || items.len() <= 1 {
        return std::iter::once(0..items.len()).collect();
    }
    let mut pages: Vec<Range<usize>> = Vec::new();
    let mut first = 0;
    let mut used = MENU_HEIGHT;
    for (index, width) in widths.iter().enumerate() {
        if index > first && used + SEPARATOR_WIDTH + width > max_width {
            pages.push(first..index);
            first = index;
            used = MENU_HEIGHT;
        }
        used += if index > first {
            SEPARATOR_WIDTH + width
        } else {
            *width
        };
    }
    pages.push(first..items.len());
    pages
}

// How far a menu shows. It goes fast and comes back after a delay.
struct MenuMotion {
    progress: RefCell<Animatable<f32>>,
    was_visible: Cell<bool>,
}

impl MenuMotion {
    // Fades toward `visible`, in after `delay_ms`, and returns how far the menu
    // shows now.
    fn toward(&self, visible: bool, delay_ms: u64) -> f32 {
        let mut progress = self.progress.borrow_mut();
        if self.was_visible.replace(visible) != visible {
            let (target, spec) = if visible {
                let fade = AnimationSpec::tween(MENU_MATERIALIZE_MS, Easing::EaseOut);
                (1.0, fade.with_delay(delay_ms))
            } else {
                let fade = AnimationSpec::tween(MENU_DISSOLVE_MS, Easing::LinearEasing);
                (0.0, fade)
            };
            progress.animateTo(target, AnimationType::Tween(spec));
        }
        let shown = progress.state();
        drop(progress);
        shown.value().clamp(0.0, 1.0)
    }
}

// What changes in an open menu.
#[derive(Clone, Copy)]
pub(super) struct MenuState {
    pub(super) page: MutableState<usize>,
    // The item that the keyboard or the mouse stands on.
    pub(super) marked: MutableState<Option<usize>>,
    // Whether the disc of a menu that is wider than its window is pressed.
    disc_pressed: MutableState<bool>,
}

impl MenuState {
    // Turns to the next of `pages` pages, or from the last one to the first.
    fn turn(self, pages: usize) {
        self.marked.set(None);
        self.page
            .update(|page| *page = ((*page).min(pages - 1) + 1) % pages);
    }
}

// One of the `count` pages of a menu, `width` wide.
#[derive(Clone)]
struct MenuPage {
    items: Vec<TextMenuItem>,
    // The place of the page's first item in the menu.
    first: usize,
    width: f32,
    count: usize,
    on_light: bool,
}

impl MenuPage {
    // The page `index` of `pages` of `items`, or the last one.
    fn of(items: &[TextMenuItem], pages: &[Range<usize>], index: usize, on_light: bool) -> Self {
        let page = pages[index.min(pages.len() - 1)].clone();
        let first = page.start;
        let items = items[page].to_vec();
        let style = menu_text_style(on_light);
        let mut width: f32 = items.iter().map(|item| item_width(item, &style)).sum();
        width += SEPARATOR_WIDTH * items.len().saturating_sub(1) as f32;
        if pages.len() > 1 {
            width += MENU_HEIGHT;
        }
        Self {
            items,
            first,
            width,
            count: pages.len(),
            on_light,
        }
    }
}

/// Where a text edit menu belongs, in window coordinates: centred on
/// `center_x`, over the line that runs from `line_top` to `line_bottom`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuAnchor {
    /// The selection's or the caret's centre.
    pub center_x: f32,
    /// The top of the selection's first line, or the caret's line.
    pub line_top: f32,
    /// The bottom of that line.
    pub line_bottom: f32,
}

impl MenuAnchor {
    pub(super) fn over(line: Rect, center_x: f32) -> Self {
        Self {
            center_x,
            line_top: line.y,
            line_bottom: line.y + line.height,
        }
    }

    fn rect(self) -> Rect {
        Rect {
            x: self.center_x,
            y: self.line_top,
            width: 0.0,
            height: self.line_bottom - self.line_top,
        }
    }

    fn place_in(self, width: f32, viewport_width: f32) -> Rect {
        let max_width = if viewport_width > 0.0 {
            viewport_width - 2.0 * MENU_SCREEN_MARGIN
        } else {
            f32::INFINITY
        };
        let area = PopupArea::from_bounds(Rect {
            x: MENU_SCREEN_MARGIN,
            y: MENU_SCREEN_MARGIN,
            width: max_width,
            height: f32::INFINITY,
        });
        place_beside_anchor(
            self.rect(),
            Size {
                width,
                height: MENU_HEIGHT,
            },
            Some(area),
            AnchorPlacement {
                candidates: &[PopupCandidate::above(MENU_GAP_ABOVE_LINE)],
                fallback: PopupCandidate::below(MENU_GAP_ABOVE_LINE),
                cross_align: PopupCrossAlign::Center,
                clamp: PopupClamp::CrossAxisOnly,
            },
        )
        .bounds
    }

    /// The menu's top edge: its bottom rides `MENU_GAP_ABOVE_LINE` above the
    /// line, or, when that would cross the window's top margin, its top rides
    /// the same gap below the line.
    pub fn menu_top(self) -> f32 {
        self.place_in(0.0, 0.0).y
    }
}

// Where the menu of a selection or a caret shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MenuPlace {
    // Over the text it acts on.
    Text,
    // At the point of the window of a secondary click.
    Click(Point),
}

impl MenuPlace {
    // The window's part that the system's menu belongs to. `text` is the one of
    // the selection or the caret.
    pub(crate) fn anchor(self, text: Rect) -> Rect {
        match self {
            Self::Text => text,
            Self::Click(at) => Rect::from_origin_size(at, Size::ZERO),
        }
    }

    pub(crate) fn clicked(self) -> Option<Point> {
        match self {
            Self::Text => None,
            Self::Click(at) => Some(at),
        }
    }
}

/// The liquid-glass text edit menu.
///
/// * `anchor` — the line it belongs over; the capsule is centred on it,
///   clamped to the screen margin, and sits above it where the window has
///   room and below it where it does not.
/// * `visible` — false while a handle drag is in flight; the menu dissolves
///   and rematerializes per the measured timings (it stays mounted while
///   fading).
/// * `items` — the actions.
#[composable]
pub fn LiquidTextMenu(anchor: MenuAnchor, visible: bool, items: Vec<TextMenuItem>) {
    TextMenu(anchor, visible, MENU_RETURN_DELAY_MS, None, items);
}

// The menu of a secondary click at `at`. It opens at once, and a press beside it
// calls `on_dismiss`.
#[composable(no_skip)]
pub(crate) fn ClickedTextMenu(
    at: Point,
    items: Vec<TextMenuItem>,
    on_dismiss: impl Fn() + 'static,
) {
    let anchor = MenuAnchor::over(Rect::from_origin_size(at, Size::ZERO), at.x);
    TextMenu(anchor, true, 0, Some(Rc::new(on_dismiss)), items);
}

#[composable(no_skip)]
fn TextMenu(
    anchor: MenuAnchor,
    visible: bool,
    delay_ms: u64,
    on_dismiss: Option<Rc<dyn Fn()>>,
    items: Vec<TextMenuItem>,
) {
    if items.is_empty() {
        return;
    }
    let motion = remember(|| {
        let runtime = with_current_composer(|composer| composer.runtime_handle());
        Rc::new(MenuMotion {
            progress: RefCell::new(Animatable::new(0.0, runtime)),
            was_visible: Cell::new(false),
        })
    })
    .with(Rc::clone);
    let state = remember(|| MenuState {
        page: mutableStateOf(0),
        marked: mutableStateOf(None),
        disc_pressed: mutableStateOf(false),
    })
    .with(|state| *state);
    // One menu shows at a time.
    DisposableEffect((), |scope| {
        dismiss_text_menu();
        scope.on_dispose(|| {})
    });

    let shown = motion.toward(visible, delay_ms);
    if !visible && shown <= 0.01 {
        return;
    }

    let on_light = local_on_light_surface().current();
    let viewport = local_popup_viewport().current().get();
    let max_width = if viewport.width > 0.0 {
        viewport.width - 2.0 * MENU_SCREEN_MARGIN
    } else {
        f32::INFINITY
    };
    let pages = paginate(&items, &menu_text_style(on_light), max_width);
    let page = MenuPage::of(&items, &pages, state.page.value(), on_light);
    let place = anchor.place_in(page.width, viewport.width);
    let capsule = move || MenuCapsule(page.clone(), state, shown);
    let at = Point::new(place.x, place.y);
    match on_dismiss {
        Some(on_dismiss) => {
            let keys = MenuKeys {
                items,
                pages,
                state,
                direction: crate::layout_direction(),
                close: Rc::clone(&on_dismiss),
            };
            PopupBesideFocus(
                at,
                on_dismiss,
                Rc::new(move |event| keys.take(event)),
                capsule,
            );
        }
        None => Popup(Rect::default(), at, capsule),
    }
}

// The glass of a menu, and `page` on it. `shown` runs from 0 to 1 as it fades in.
#[composable(no_skip)]
fn MenuCapsule(page: MenuPage, state: MenuState, shown: f32) {
    let size = Size {
        width: page.width,
        height: MENU_HEIGHT,
    };
    Box(
        keeps_selection().size(size),
        BoxSpec::default(),
        move || {
            MenuGlass(size, shown);
            let page = page.clone();
            BackdropInk(size, shown, move || {
                let page = page.clone();
                Row(
                    Modifier::empty().size(size),
                    RowSpec::default().vertical_alignment(
                        cranpose_ui_layout::VerticalAlignment::CenterVertically,
                    ),
                    move || MenuItems(page.clone(), state),
                );
            });
        },
    );
}

#[composable(no_skip)]
fn MenuGlass(size: Size, shown: f32) {
    let density = crate::current_density();
    let shape = LayerShape::Rounded(RoundedCornerShape::uniform(1.0e6));
    Box(
        Modifier::empty()
            .size(size)
            .drop_shadow(shape, move |scope| {
                scope.radius = 16.0;
                scope.spread = -2.0;
                scope.offset.y = 0.0;
                scope.color = Color(1.0, 1.0, 1.0, 0.12 * shown * (1.0 - shown));
                scope.cutout = true;
            })
            .graphics_layer(move || GraphicsLayer {
                alpha: shown,
                backdrop_effect: (shown > 0.001).then(|| {
                    liquid_menu_glass_effect(
                        (size.width, size.height),
                        MENU_BLUR_DP * density,
                        shown,
                    )
                }),
                shape,
                clip: true,
                ..Default::default()
            }),
        BoxSpec::default(),
        || {},
    );
}

// The labels of `page` with hairlines between them, then the disc of the pages
// that do not fit.
#[composable(no_skip)]
fn MenuItems(page: MenuPage, state: MenuState) {
    for (index, item) in page.items.iter().enumerate() {
        if index > 0 {
            Box(
                Modifier::empty()
                    .size(Size {
                        width: SEPARATOR_WIDTH,
                        height: SEPARATOR_HEIGHT,
                    })
                    .background(faint_ink(page.on_light, SEPARATOR_COVERAGE)),
                BoxSpec::default(),
                || {},
            );
        }
        MenuItemCell(
            item.clone(),
            page.first + index,
            state.marked,
            page.on_light,
        );
    }
    if page.count > 1 {
        TurnPage(state, page.count, page.on_light);
    }
}

// The item `at` of a menu, as high as the menu. It lies on a faint pill while
// the keyboard or the mouse stands on it.
#[composable(no_skip)]
fn MenuItemCell(
    item: TextMenuItem,
    at: usize,
    marked: MutableState<Option<usize>>,
    on_light: bool,
) {
    let mut cell = Modifier::empty().height(MENU_HEIGHT);
    if marked.value() == Some(at) {
        let ink = Brush::solid(faint_ink(on_light, DISC_COVERAGE));
        cell = cell.draw_behind(move |scope: &mut dyn DrawScope| {
            let size = scope.size();
            let pill = Rect {
                x: MARK_INSET,
                y: MARK_INSET,
                width: size.width - 2.0 * MARK_INSET,
                height: size.height - 2.0 * MARK_INSET,
            };
            let radii = CornerRadii::uniform(pill.height * 0.5);
            scope.draw_round_rect_at(pill, ink.clone(), radii);
        });
    }
    let cell = cell
        .then(marked_under_mouse(at, marked))
        .then(menu_item_pointer_input(
            &item.label,
            Rc::clone(&item.action),
        ));
    let center = BoxSpec::default().content_alignment(cranpose_ui_layout::Alignment::CENTER);
    Box(cell, center, move || {
        let button = read_as_button(Rc::clone(&item.action));
        match item.face {
            ItemFace::Label => {
                Text(
                    item.label.clone(),
                    Modifier::empty()
                        .padding_each(ITEM_PADDING, 0.0, ITEM_PADDING, 2.0)
                        .then(button),
                    menu_text_style(on_light),
                );
            }
            ItemFace::Dots => Dots(item.label.clone(), button, on_light),
        }
    });
}

// Three dots that a reader calls `name`.
#[composable(no_skip)]
fn Dots(name: String, button: Modifier, on_light: bool) {
    let ink = Brush::solid(menu_fg(on_light));
    Box(
        Modifier::empty()
            .size(Size {
                width: MENU_HEIGHT,
                height: MENU_HEIGHT,
            })
            .then(button)
            .semantics(move |config| config.content_description = Some(name.clone()))
            .draw_behind(move |scope: &mut dyn DrawScope| {
                let size = scope.size();
                for step in [-1.0, 0.0, 1.0] {
                    let center =
                        Point::new(DOT_STEP.mul_add(step, size.width * 0.5), size.height * 0.5);
                    scope.draw_circle(ink.clone(), center, DOT_RADIUS);
                }
            }),
        BoxSpec::default(),
        || {},
    );
}

// The disc at the end of a menu of `pages` pages, which turns to the next one.
#[composable(no_skip)]
fn TurnPage(state: MenuState, pages: usize, on_light: bool) {
    let coverage = if state.disc_pressed.value() {
        DISC_PRESSED_COVERAGE
    } else {
        DISC_COVERAGE
    };
    Box(
        Modifier::empty()
            .size(Size {
                width: MENU_HEIGHT,
                height: MENU_HEIGHT,
            })
            .background(faint_ink(on_light, coverage))
            .rounded_corners(MENU_HEIGHT * 0.5)
            .then(disc_pointer_input(state, pages))
            .then(read_as_button(Rc::new(move || state.turn(pages)))),
        BoxSpec::default().content_alignment(cranpose_ui_layout::Alignment::CENTER),
        move || {
            Text(
                "\u{203A}".to_string(),
                Modifier::empty(),
                menu_text_style(on_light),
            );
        },
    );
}

#[cfg(test)]
#[path = "tests/text_selection_menu_tests.rs"]
mod tests;
