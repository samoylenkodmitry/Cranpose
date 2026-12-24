// An open menu over the screen: its glass card, which morphs out of its source
// or grows as a whole, and the rows on it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_animation::{Animatable, AnimationSpec, AnimationType, spring};
use cranpose_core::{
    MutableState, SideEffect, State, mutableStateOf, remember, rememberMutableStateOf,
    with_current_composer,
};
use cranpose_macros::composable;
use cranpose_ui::{
    Modifier, SemanticsWidgetRole, Size,
    widgets::{Box, BoxSpec, Column, ColumnSpec, PopupDismissableWhen},
};
use cranpose_ui_graphics::{Color, GraphicsLayer, Point, Rect, RenderEffect, TransformOrigin};

use super::{
    glass_surface::menu_material,
    menu::LiquidMenuSpec,
    menu_gesture::LiquidMenuGesture,
    menu_growth::{MenuPhase, rememberMenuPhase},
    menu_item::{LiquidMenuEntry, menu_display_rows, menu_items_changed},
    menu_morph::{
        MenuMotion, MenuShape, menu_absorbed_shape_presence, menu_absorbed_visual_phase,
        menu_content_alpha, menu_content_blur, menu_content_progress, menu_content_scale,
        menu_ellipse_blend, menu_geometry_phase, menu_morph_geometry, menu_surface_phase,
        menu_vertical_rebound, smoothstep,
    },
    menu_placement::{MenuArea, MenuPlacement},
    menu_row::{MenuRows, menu_item_rows},
    menu_trigger::{AbsorbedSourceVisual, LiquidMenuAbsorbedSource},
};
use crate::{
    GlassMorph,
    material::{GlassDynamics, LiquidModifierExt},
    theme::{liquid_colors, liquid_typography},
};

const SHADOW_PAD: f32 = 48.0;
const RADIUS: f32 = 32.0;
const CONTENT_INSET_Y: f32 = 10.0;
// A held pointer that rests this long on a row that keeps the menu open runs it.
const DWELL_MS: u64 = 450;

pub(super) struct OpenMenu {
    pub(super) expanded: bool,
    pub(super) anchor: Rect,
    pub(super) spec: LiquidMenuSpec,
    pub(super) absorbed: Vec<LiquidMenuAbsorbedSource>,
    pub(super) gesture: LiquidMenuGesture,
    pub(super) items: Rc<Vec<LiquidMenuEntry>>,
    pub(super) on_dismiss: Rc<dyn Fn()>,
}

impl OpenMenu {
    fn run(&self, row: usize) {
        if let Some(action) = self.items.get(row).and_then(|entry| entry.action.as_ref()) {
            action();
        }
    }

    // Runs `row` and closes the menu unless the row keeps it open.
    fn commit(&self, row: usize) {
        self.run(row);
        if !self.items[row].item.keeps_open {
            (self.on_dismiss)();
        }
    }
}

#[composable(no_skip)]
pub(super) fn MenuSurface(menu: OpenMenu) {
    let menu = Rc::new(menu);
    let OpenMenu { expanded, spec, .. } = *menu;
    let visible = remember(|| mutableStateOf(false)).with(|visible| *visible);
    if expanded && !visible.get_non_reactive() {
        visible.set(true);
        menu.gesture.open_menu();
    }
    if !expanded && !visible.get() {
        return;
    }
    let hovered = menu.gesture.hovered_item(&menu.items);
    let dwelt = rememberDwell(&menu, hovered);
    if menu.gesture.is_released() {
        let menu = Rc::clone(&menu);
        SideEffect(move || {
            let chosen = menu.gesture.take_released_item(&menu.items);
            if let Some(row) = chosen.filter(|_| menu.expanded && chosen != dwelt) {
                menu.commit(row);
            }
        });
    }
    let phase = rememberMenuPhase(MenuMotion::of(expanded), spec.placement.growth());
    if phase.gone {
        visible.set(false);
        let gesture = menu.gesture.clone();
        SideEffect(move || gesture.close_menu());
        return;
    }
    let node = rememberMutableStateOf(|| Size::ZERO);
    let resize = rememberResize(&menu, phase.grow, node);
    let height = (node.get().height - SHADOW_PAD * 2.0).max(0.0);
    let placed = spec.place(menu.anchor, MenuArea::current(), height);
    let origin = Point::new(placed.bounds.x - SHADOW_PAD, placed.bounds.y - SHADOW_PAD);
    let dismiss = Rc::clone(&menu.on_dismiss);
    PopupDismissableWhen(
        expanded,
        menu.anchor,
        Point::new(origin.x - menu.anchor.x, origin.y - menu.anchor.y),
        move || dismiss(),
        move || {
            let card = CardPlace {
                placed,
                origin,
                node,
            };
            MenuCard(Rc::clone(&menu), phase, card, resize.clone(), hovered);
        },
    );
}

// The row that the rest of a held pointer already ran. A held pointer runs an
// accordion row by resting on it, once.
#[composable(no_skip)]
fn rememberDwell(menu: &Rc<OpenMenu>, hovered: Option<usize>) -> Option<usize> {
    let gate = remember_animatable(0.0);
    let resting = remember(|| Rc::new(Cell::new(None::<usize>))).with(Rc::clone);
    let ran = remember(|| Rc::new(Cell::new(None::<usize>))).with(Rc::clone);
    let accordion = hovered.filter(|row| {
        menu.items
            .get(*row)
            .is_some_and(|entry| entry.item.keeps_open)
    });
    let dwelt = ran.get();
    if accordion != resting.get() {
        resting.set(accordion);
        ran.set(None);
        let mut gate = gate.borrow_mut();
        gate.snapTo(0.0);
        if accordion.is_some() {
            gate.animateTo(1.0, AnimationType::Tween(AnimationSpec::linear(DWELL_MS)));
        }
    }
    let rested = gate.borrow().state().get() >= 1.0;
    if let Some(row) = resting
        .get()
        .filter(|row| rested && ran.get() != Some(*row))
    {
        ran.set(Some(row));
        let menu = Rc::clone(menu);
        SideEffect(move || menu.run(row));
    }
    dwelt
}

#[composable(no_skip)]
fn remember_animatable(initial: f32) -> Rc<RefCell<Animatable<f32>>> {
    remember(|| {
        let runtime = with_current_composer(|composer| composer.runtime_handle());
        Rc::new(RefCell::new(Animatable::new(initial, runtime)))
    })
    .with(Rc::clone)
}

// The change of an open card to the height of other rows.
#[derive(Clone)]
struct Resize {
    from: Rc<Cell<f32>>,
    progress: State<f32>,
}

#[composable(no_skip)]
fn rememberResize(menu: &OpenMenu, grow: State<f32>, node: MutableState<Size>) -> Resize {
    let progress = remember_animatable(1.0);
    let from = remember(|| Rc::new(Cell::new(0.0_f32))).with(Rc::clone);
    let changed = remember(|| RefCell::new(None::<Rc<Vec<LiquidMenuEntry>>>))
        .with(|last| menu_items_changed(last, &menu.items));
    if changed && menu.expanded && grow.get() > 0.5 && node.get().height > 1.0 {
        from.set(node.get().height);
        let mut progress = progress.borrow_mut();
        progress.snapTo(0.0);
        progress.animateTo(1.0, spring(0.78, 170.0));
    }
    let progress = progress.borrow().state();
    Resize { from, progress }
}

// Where the card stands, and the size of its node once measured.
#[derive(Clone, Copy)]
struct CardPlace {
    placed: MenuPlacement,
    origin: Point,
    node: MutableState<Size>,
}

impl CardPlace {
    fn width(&self) -> f32 {
        self.placed.bounds.width
    }

    // The card with the room for its shadow.
    fn bounds(&self) -> Rect {
        Rect {
            x: self.origin.x,
            y: self.origin.y,
            width: self.width() + SHADOW_PAD * 2.0,
            height: self.node.get().height,
        }
    }
}

type Glow = Rc<Cell<Option<(f32, f32)>>>;

#[composable(no_skip)]
fn MenuCard(
    menu: Rc<OpenMenu>,
    phase: MenuPhase,
    place: CardPlace,
    resize: Resize,
    gesture_hover: Option<usize>,
) {
    let colors = liquid_colors();
    let glow: Glow = remember(|| Rc::new(Cell::new(None))).with(Rc::clone);
    let hovered = remember(|| mutableStateOf(None::<usize>)).with(|hovered| *hovered);
    glow.set(gesture_hover.or_else(|| hovered.get()).map(|row| {
        let rect = menu.gesture.item_rect(row).get();
        (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5)
    }));
    let glass = CardGlass {
        phase,
        place,
        resize: resize.clone(),
        source: MenuShape::capsule(
            place.placed.source.x + place.placed.source.width * 0.5 - place.origin.x,
            place.placed.source.y + place.placed.source.height * 0.5 - place.origin.y,
            place.placed.source.width,
            place.placed.source.height,
        ),
        absorbed: menu
            .absorbed
            .iter()
            .filter_map(|absorbed| MenuShape::from_window_rect(absorbed.rect, place.origin))
            .collect(),
        birth_milk: if colors.is_dark {
            Color::from_rgba_u8(208, 204, 214, 240)
        } else {
            Color::from_rgba_u8(246, 247, 250, 210)
        },
        glow,
    };
    let card = Modifier::empty()
        .role(SemanticsWidgetRole::Menu)
        .pane_title("Menu")
        .report_size_state(place.node)
        .then(phase.growth(menu.anchor, place.bounds()))
        .glass_effect_with(menu_material(colors.label, RADIUS), move || {
            glass.dynamics()
        })
        .width(place.width() + SHADOW_PAD * 2.0);
    let rows = Rc::new(MenuRows {
        typography: liquid_typography(),
        has_checks: menu.items.iter().any(|entry| entry.item.checked),
        colors,
        hovered,
        gesture: menu.gesture.clone(),
        gesture_hover,
    });
    let path = menu_geometry_phase(phase.motion, phase.appear).path;
    let source = menu_absorbed_visual_phase(phase.appear, path);
    let scale = (source.scale_x, source.scale_y);
    AbsorbedControls(
        &menu.absorbed,
        place.origin,
        source.backdrop_alpha,
        0.0,
        scale,
    );
    let on_card = Rc::clone(&menu);
    Box(card, BoxSpec::default(), move || {
        CardRows(
            Rc::clone(&on_card.items),
            Rc::clone(&rows),
            phase,
            place.placed,
            resize.clone(),
        );
    });
    let (alpha, blur) = (source.foreground_alpha, source.foreground_blur);
    AbsorbedControls(&menu.absorbed, place.origin, alpha, blur, scale);
}

#[composable(no_skip)]
fn AbsorbedControls(
    controls: &[LiquidMenuAbsorbedSource],
    origin: Point,
    alpha: f32,
    blur: f32,
    (scale_x, scale_y): (f32, f32),
) {
    for control in controls.iter().cloned() {
        AbsorbedSourceVisual(control, origin, alpha, blur, scale_x, scale_y);
    }
}

// The glass of the card: its shape on the way from the source to the card and
// what the source and the absorbed controls add to it.
struct CardGlass {
    phase: MenuPhase,
    place: CardPlace,
    resize: Resize,
    source: MenuShape,
    absorbed: Vec<MenuShape>,
    birth_milk: Color,
    glow: Glow,
}

impl CardGlass {
    // The card at rest in its node, at the height of its rows or on the way
    // there from the height of the rows before.
    fn target(&self) -> MenuShape {
        let card = |node: f32| (node - SHADOW_PAD * 2.0).max(24.0);
        let measured = card(self.place.node.get().height);
        let resized = self.resize.progress.get();
        let from = self.resize.from.get();
        let height = if from > 1.0 {
            let from = card(from);
            from + (measured - from) * resized.max(0.0)
        } else {
            measured
        };
        let width = self.place.width();
        MenuShape {
            center_x: width * 0.5 + SHADOW_PAD,
            center_y: SHADOW_PAD + height * 0.5,
            width,
            height,
            radius: (height * 0.32).clamp(26.0, RADIUS),
        }
    }

    // The absorbed controls that the glass still covers.
    fn sources(&self, path: f32) -> Vec<(f32, f32, f32, f32, f32)> {
        let presence = menu_absorbed_shape_presence(path);
        if self.phase.motion == MenuMotion::Closing || presence <= 0.01 {
            return Vec::new();
        }
        self.absorbed
            .iter()
            .map(|shape| {
                (
                    shape.center_x,
                    shape.center_y,
                    shape.width * presence,
                    shape.height * presence,
                    -1.0,
                )
            })
            .collect()
    }

    fn dynamics(&self) -> GlassDynamics {
        let MenuPhase { motion, appear, .. } = self.phase;
        let opening = motion == MenuMotion::Opening;
        let size = self.place.node.get();
        let geometry =
            menu_morph_geometry(motion, appear, self.source, &self.absorbed, self.target());
        let path = geometry.path;
        let start = if opening {
            geometry.source
        } else {
            self.source
        };
        let target = geometry.target;
        let surface = menu_surface_phase(motion, appear, path);
        let mut bulge_direction =
            (target.center_y - start.center_y).atan2(target.center_x - start.center_x);
        if !opening {
            bulge_direction += std::f32::consts::PI;
        }
        let activity = smoothstep(0.0, if opening { 0.42 } else { 0.12 }, path);
        let origin = self.place.origin;
        GlassDynamics {
            activity: Some(activity),
            resting_tint: Some(self.birth_milk),
            touch: self
                .glow
                .get()
                .map(|(x, y)| (x - origin.x, y - origin.y, 1.0)),
            morph: Some(GlassMorph {
                node_size: (size.width.max(1.0), size.height.max(1.0)),
                primary: geometry.primary.as_glass_shape(),
                shapes: self.sources(path),
                glue: surface.glue,
                wobble_amplitude: surface.wobble,
                wobble_phase: path * 8.0,
                bulge_amplitude: surface.bulge,
                bulge_direction,
                ellipse_blend: menu_ellipse_blend(path),
                ..GlassMorph::default()
            }),
            ..GlassDynamics::default()
        }
    }
}

// The rows on the card, which sharpen and come up to size as the card opens.
#[composable(no_skip)]
fn CardRows(
    items: Rc<Vec<LiquidMenuEntry>>,
    rows: Rc<MenuRows>,
    phase: MenuPhase,
    placed: MenuPlacement,
    resize: Resize,
) {
    let titled = menu_display_rows(&items, placed.rows)
        .next()
        .is_some_and(|(row, _)| items[row].item.header);
    let top = if titled { 0.0 } else { CONTENT_INSET_Y };
    let resized = resize.progress.get().clamp(0.0, 1.0);
    let content = menu_content_progress(phase.motion, phase.appear, phase.reveal)
        * (0.45 + 0.55 * smoothstep(0.35, 1.0, resized));
    let pivot_y = f32::from(u8::from(placed.grows_up));
    let source_middle = placed.source.x + placed.source.width * 0.5;
    let transform_origin = TransformOrigin {
        pivot_fraction_x: ((source_middle - placed.bounds.x) / placed.bounds.width).clamp(0.0, 1.0),
        pivot_fraction_y: pivot_y,
    };
    let translation_y = if phase.motion == MenuMotion::Opening {
        menu_vertical_rebound(menu_geometry_phase(phase.motion, phase.appear).path)
            * (1.0 - 2.0 * pivot_y)
    } else {
        0.0
    };
    let (scale, blur) = (menu_content_scale(content), menu_content_blur(content));
    let sharpened = Modifier::empty()
        .fill_max_width()
        .graphics_layer(move || GraphicsLayer {
            alpha: menu_content_alpha(content),
            scale_x: scale,
            scale_y: scale,
            transform_origin,
            translation_y,
            render_effect: (blur > 0.35).then(|| RenderEffect::blur(blur)),
            ..GraphicsLayer::default()
        });
    Box(
        Modifier::empty().fill_max_width().padding(SHADOW_PAD),
        BoxSpec::default(),
        move || {
            let (items, rows) = (Rc::clone(&items), Rc::clone(&rows));
            Column(
                sharpened
                    .clone()
                    .padding_each(0.0, top, 0.0, CONTENT_INSET_Y),
                ColumnSpec::default(),
                move || {
                    menu_item_rows(&items, menu_display_rows(&items, placed.rows), &rows);
                },
            );
        },
    );
}
