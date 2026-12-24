use std::{
    cell::Cell,
    fmt,
    hash::{Hash, Hasher},
    rc::Rc,
    time::Duration,
};

use cranpose_animation::{Lerp, animate_float_as_state_with_initial, spring};
use cranpose_core::{
    MovableContent, MutableState, SideEffect, State, derivedStateOf, mutableStateOf, remember,
    rememberMovableContentOf, rememberMutableStateOf,
};
use cranpose_foundation::{
    DelegatableNode, InvalidationKind, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState, PointerInputNode, impl_pointer_input_node,
};
use cranpose_macros::composable;
use cranpose_ui::{
    DragAfterLongPress, Key, KeyEvent, KeyEventType, Modifier, PointerButton, PointerButtons,
    PointerEvent, PointerEventKind, Rect, Size,
    widgets::{Box, BoxSpec, Popup},
};
use cranpose_ui_graphics::{Brush, Color, Dp, GraphicsLayer, Point, Shadow};

use super::{
    LiquidMenu, LiquidMenuGesture, LiquidMenuPlacement, LiquidMenuScope, LiquidMenuSpec,
    alert_dialog::modal_dim,
    menu_placement::MenuArea,
    press_growth::{PressGrowth, grown},
};
use crate::material::LiquidShape;

// The iOS 27 context menu, measured on the simulator at 3x: a long press
// lifts the content in place at 1.15 times its size, under a soft shadow,
// and dims the rest of the screen as a modal dialog does, with no blur. The
// preview keeps 16 points inside the safe area. The menu sits 16 points
// below it, or above it when no room is left below. A custom preview keeps
// its own size and rounds its corners by 32 points.
//
// Native presents the menu 750 ms after the touch goes down: in four
// recordings its main thread stops to do so 735 to 757 ms after it.
const LONG_PRESS: Duration = Duration::from_millis(750);
const LIFT_SCALE: f32 = 1.15;
const MENU_GAP: f32 = 16.0;
const PREVIEW_RADIUS: f32 = 32.0;
// The light backdrop reads 30 levels darker at the preview's edge and still
// 7 levels darker 27 points out: a Gaussian of a sigma of 22.4 points.
const SHADOW_RADIUS: f32 = 41.0;
const SHADOW_ALPHA: f32 = 0.3;
// The dim and the lift of a menu that opens and of one that closes, both in
// two recordings: a spring of 850 passes half of the opening in 58 ms and
// 0.97 of it in 175 ms, a spring of 400 passes half of the return in 84 ms.
const OPEN_STIFFNESS: f32 = 850.0;
const CLOSE_STIFFNESS: f32 = 400.0;

/// A region whose long press lifts `content` above the dimmed screen at
/// 1.15 times its size and opens a menu of `actions` beside it. A tap on an
/// action runs it and closes the menu; a tap anywhere else closes it. The
/// press that opened the menu can slide onto an action instead, and lifting
/// there runs it.
/// `shape` is the outline of the content, which the shadow of the lifted
/// content follows. Readers open the menu through the action named
/// `reader_label`. The lifted content is the content itself, moved, so it
/// keeps its state.
///
/// With a mouse and a keyboard, a secondary click opens the menu at the
/// pointer, and a drag of the held button chooses an action too. The menu
/// key or Shift+F10 opens it below the content while focus is inside it. The
/// content stays in place both times. The open menu is a modal dialog: it
/// takes focus, readers see only it, and Escape closes it.
///
/// SwiftUI's `contextMenu(menuItems:)` and UIKit's
/// `UIContextMenuInteraction`.
#[composable]
pub fn LiquidContextMenu(
    modifier: Modifier,
    shape: LiquidShape,
    reader_label: impl Into<String>,
    actions: impl Fn(&LiquidMenuScope) + 'static,
    content: impl Fn() + 'static,
) {
    // Only this shell is generic, so every call site shares the body below.
    let content = rememberMovableContentOf(content);
    ContextMenuBody(
        modifier,
        reader_label.into(),
        Rc::new(actions),
        Lift::Content(shape),
        content,
    );
}

/// [`LiquidContextMenu`] that lifts `preview` in place of the content: at
/// its own size, centred on the content, its corners rounded by 32 points.
/// The content stays in place, hidden while the menu is open.
///
/// SwiftUI's `contextMenu(menuItems:preview:)`.
#[composable]
pub fn LiquidContextMenuWithPreview(
    modifier: Modifier,
    reader_label: impl Into<String>,
    actions: impl Fn(&LiquidMenuScope) + 'static,
    preview: impl Fn() + 'static,
    content: impl Fn() + 'static,
) {
    let content = rememberMovableContentOf(content);
    ContextMenuBody(
        modifier,
        reader_label.into(),
        Rc::new(actions),
        Lift::Preview(Rc::new(preview)),
        content,
    );
}

// What a long press lifts above the screen.
#[derive(Clone)]
enum Lift {
    // The content itself, with the outline its shadow follows.
    Content(LiquidShape),
    // A preview of its own.
    Preview(Rc<dyn Fn()>),
}

impl Lift {
    fn scale(&self) -> f32 {
        match self {
            Self::Content(_) => LIFT_SCALE,
            Self::Preview(_) => 1.0,
        }
    }

    fn shape(&self) -> LiquidShape {
        match self {
            Self::Content(shape) => *shape,
            Self::Preview(_) => LiquidShape::RoundedRect(PREVIEW_RADIUS),
        }
    }
}

// Where the open menu stands.
#[derive(Clone, Copy, PartialEq)]
enum Opened {
    // Beside the content, which a long press lifted from where it stood.
    Lifted(Rect),
    // Below the content standing there, where the menu key opened it.
    Below(Rect),
    // At the point a secondary click opened it.
    At(Point),
}

// What a region composes beside its content.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    // Nothing: no press began on it yet.
    Untouched,
    // The growth of its content under a press.
    Pressed,
    // Its menu, which outlasts `MenuStates::open` by its closing motion.
    Menu(Opened),
}

// One context menu, which its region and its popup share.
struct MenuStates {
    open: MutableState<bool>,
    stage: MutableState<Stage>,
    gesture: LiquidMenuGesture,
    growth: PressGrowth,
    // Where the region shows in the window. Only an opening menu reads it, so
    // a scroll composes no region.
    region: Rc<Cell<Rect>>,
}

impl MenuStates {
    fn new() -> Self {
        Self {
            open: mutableStateOf(false),
            stage: mutableStateOf(Stage::Untouched),
            gesture: LiquidMenuGesture::new(),
            growth: PressGrowth::default(),
            region: Rc::new(Cell::new(Rect::EMPTY)),
        }
    }

    // The place of the region, without the growth of its content.
    fn place(&self) -> Rect {
        self.growth.ungrown(self.region.get())
    }

    fn open(&self, opened: Opened) {
        self.growth.keep();
        self.stage.set(Stage::Menu(opened));
        self.open.set(true);
    }

    fn close(&self) {
        self.growth.clear();
        self.open.set(false);
    }

    // The stage with the menu closed.
    fn idle_stage(&self) -> Stage {
        match self.growth.state() {
            Some(_) => Stage::Pressed,
            None => Stage::Untouched,
        }
    }

    // Follows the press that opened the menu over its rows.
    fn on_drag(&self, step: DragAfterLongPress) {
        match step {
            DragAfterLongPress::Start(at) => {
                self.gesture.hold(at);
                self.open(Opened::Lifted(self.place()));
            }
            DragAfterLongPress::Drag(to) => self.gesture.move_to(to),
            DragAfterLongPress::End(at) => self.gesture.release(at),
            DragAfterLongPress::Cancel => self.gesture.cancel(),
        }
    }
}

// Whether `event` presses the secondary button with no other button held: the
// first press of a gesture, as Compose's context menu detector takes it. A
// secondary press while the primary is held leaves that press to click.
fn starts_with_secondary_press(event: &PointerEvent) -> bool {
    event.kind == PointerEventKind::ButtonDown(PointerButton::Secondary)
        && event.buttons == PointerButtons::NONE.with(PointerButton::Secondary)
}

#[derive(Clone)]
struct PressElement {
    states: Rc<MenuStates>,
}

impl fmt::Debug for PressElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PressElement")
    }
}

impl PartialEq for PressElement {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.states, &other.states)
    }
}

impl Hash for PressElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "contextMenuPress".hash(state);
    }
}

// Grows the content under a press, and opens the menu on a secondary one.
fn press_dispatch(states: Rc<MenuStates>) -> Rc<dyn Fn(PointerEvent)> {
    let held = Cell::new(false);
    Rc::new(move |event: PointerEvent| {
        let at = event.global_position;
        match event.kind {
            _ if starts_with_secondary_press(&event) && !event.is_consumed() => {
                held.set(true);
                states.gesture.hold(at);
                states.open(Opened::At(at));
            }
            PointerEventKind::Move if held.get() => states.gesture.move_to(at),
            PointerEventKind::ButtonUp(PointerButton::Secondary) if held.take() => {
                states.gesture.release(at);
            }
            PointerEventKind::Cancel if held.take() => states.gesture.cancel(),
            _ => {
                states.growth.watch(&event, states.region.get());
                if states.stage.get_non_reactive() == Stage::Untouched {
                    states.stage.set(states.idle_stage());
                }
                return;
            }
        }
        event.consume();
    })
}

struct PressNode {
    dispatch: Rc<dyn Fn(PointerEvent)>,
    node_state: NodeState,
}

impl ModifierNodeElement for PressElement {
    type Node = PressNode;

    fn create(&self) -> Self::Node {
        PressNode {
            dispatch: press_dispatch(Rc::clone(&self.states)),
            node_state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.dispatch = press_dispatch(Rc::clone(&self.states));
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::POINTER_INPUT
    }
}

impl ModifierNode for PressNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        context.invalidate(InvalidationKind::PointerInput);
    }

    impl_pointer_input_node!();
}

impl DelegatableNode for PressNode {
    fn node_state(&self) -> &NodeState {
        &self.node_state
    }
}

impl PointerInputNode for PressNode {
    fn pointer_input_handler(&self) -> Option<Rc<dyn Fn(PointerEvent)>> {
        Some(Rc::clone(&self.dispatch))
    }
}

// Opens the menu at the pointer on a secondary click, and below the content
// on the menu key or Shift+F10 while focus is inside it, as desktop systems
// and browsers do, on every platform with a mouse or a keyboard. An inner
// region's menu takes the click first.
fn press_and_menu_key(states: Rc<MenuStates>) -> Modifier {
    let press = PressElement {
        states: Rc::clone(&states),
    };
    Modifier::with_element(press).on_key_event(move |event: &KeyEvent| {
        let menu_key = match event.key() {
            Key::Menu => true,
            Key::F10 => event.is_shift_pressed(),
            _ => false,
        };
        if event.type_() != KeyEventType::KeyDown || !menu_key {
            return false;
        }
        states.open(Opened::Below(states.place()));
        true
    })
}

#[composable(no_skip)]
fn ContextMenuBody(
    modifier: Modifier,
    reader_label: String,
    actions: Rc<dyn Fn(&LiquidMenuScope)>,
    lift: Lift,
    content: MovableContent,
) {
    let states = remember(|| Rc::new(MenuStates::new())).with(Rc::clone);
    let triggers = remember(|| press_and_menu_key(Rc::clone(&states))).with(Clone::clone);
    let stage = states.stage.get();
    let growth = states.growth.state();
    let (pressed, read) = (Rc::clone(&states), Rc::clone(&states));
    let region = modifier
        .report_window_rect(Rc::clone(&states.region))
        .drag_after_long_press(LONG_PRESS, move |step| pressed.on_drag(step))
        .on_long_click(reader_label, move || {
            read.open(Opened::Lifted(read.place()));
            true
        })
        .then(triggers);
    // While a lifted menu shows, the place the content leaves keeps its
    // size, and content that a preview stands in for hides.
    let (region, in_place) = match (&lift, stage) {
        (Lift::Content(_), Stage::Menu(Opened::Lifted(held))) => (region.size(held.size()), None),
        (Lift::Preview(_), Stage::Menu(Opened::Lifted(_))) => (
            region.graphics_layer_value(GraphicsLayer {
                alpha: 0.0,
                ..GraphicsLayer::default()
            }),
            Some(content.clone()),
        ),
        _ => {
            let region = match growth {
                Some(growth) => grown(region, growth),
                None => region,
            };
            (region, Some(content.clone()))
        }
    };
    Box(region, BoxSpec::default(), move || {
        if let Some(in_place) = &in_place {
            in_place.show();
        }
    });
    let Stage::Menu(opened) = stage else {
        return;
    };
    let preview_size = rememberMutableStateOf(|| Size::ZERO);
    let (open, gesture) = (states.open, states.gesture.clone());
    let progress = rememberMenuMotion(&states);
    let (anchor, placement) = match opened {
        Opened::Lifted(held) => {
            let target = lift_target(&lift, held, preview_size.get());
            let motion = LiftMotion { growth, progress };
            LiftOverlay(lift, content, held, target, preview_size, motion);
            (target, LiquidMenuPlacement::BesideAnchor { gap: MENU_GAP })
        }
        Opened::Below(region) => (region, LiquidMenuPlacement::BesideAnchor { gap: MENU_GAP }),
        Opened::At(point) => (
            Rect {
                x: point.x,
                y: point.y,
                width: 0.0,
                height: 0.0,
            },
            LiquidMenuPlacement::AtPoint,
        ),
    };
    let spec = LiquidMenuSpec::default().placement(placement);
    LiquidMenu(
        open.get(),
        anchor,
        spec,
        Vec::new(),
        gesture,
        move || states.close(),
        move |scope| actions(scope),
    );
}

// The shown menu's motion: up to 1 as it opens, back to 0 as it closes. The
// menu leaves the screen once its close, and a lifted preview's return,
// ended.
#[composable(no_skip)]
fn rememberMenuMotion(states: &Rc<MenuStates>) -> State<f32> {
    let open = states.open;
    let progress = animate_float_as_state_with_initial(
        0.0,
        if open.get() { 1.0 } else { 0.0 },
        spring(
            1.0,
            if open.get() {
                OPEN_STIFFNESS
            } else {
                CLOSE_STIFFNESS
            },
        ),
        "context-menu-lift",
    );
    let returned = derivedStateOf(move || !open.get() && progress.get() <= 0.0).get();
    let states = Rc::clone(states);
    SideEffect(move || {
        if returned {
            states.stage.set(states.idle_stage());
        }
    });
    progress
}

// Where the lifted content lands: centred on where it stood at its lifted
// size, inside the menu area.
fn lift_target(lift: &Lift, held: Rect, preview: Size) -> Rect {
    let laid = match lift {
        Lift::Content(_) => held.size(),
        Lift::Preview(_) => preview,
    };
    let (width, height) = (laid.width * lift.scale(), laid.height * lift.scale());
    let centred = Rect {
        x: held.x + (held.width - width) * 0.5,
        y: held.y + (held.height - height) * 0.5,
        width,
        height,
    };
    MenuArea::current().map_or(centred, |area| area.fit(centred))
}

// How far the content had grown under the finger when its menu opened, and
// the opening itself, from 0 to 1.
#[derive(Clone, Copy)]
struct LiftMotion {
    growth: Option<State<f32>>,
    progress: State<f32>,
}

// The dimmed screen and the lifted preview, which rise from `source` to
// `target` as the menu opens and settle back as it closes.
#[composable(no_skip)]
fn LiftOverlay(
    lift: Lift,
    content: MovableContent,
    source: Rect,
    target: Rect,
    preview_size: MutableState<Size>,
    LiftMotion { growth, progress }: LiftMotion,
) {
    let dim = Color::BLACK.with_alpha(modal_dim());
    Popup(Rect::EMPTY, Point::ZERO, move || {
        let (lift, content) = (lift.clone(), content.clone());
        Box(
            Modifier::empty().fill_max_size().draw_behind(move |scope| {
                scope.draw_rect(Brush::solid(dim.with_alpha(dim.a() * progress.get())));
            }),
            BoxSpec::default(),
            || {},
        );
        // The preview lays out at its own size, centred where it lands, and
        // the lift moves it there from its place and scales it about its
        // centre.
        let scale = lift.scale();
        let laid = Size::new(target.width / scale, target.height / scale);
        let centred = |rect: Rect| {
            Point::new(
                rect.x + (rect.width - laid.width) * 0.5,
                rect.y + (rect.height - laid.height) * 0.5,
            )
        };
        let (from, to) = (centred(source), centred(target));
        let outline = lift.shape().layer_shape();
        let preview = Modifier::empty()
            .absolute_offset_with(move || from.lerp(&to, progress.get()))
            .graphics_layer(move || {
                let growth = growth.map_or(0.0, |growth| growth.get());
                let grown = (1.0 + growth).lerp(&scale, progress.get());
                GraphicsLayer {
                    scale_x: grown,
                    scale_y: grown,
                    ..GraphicsLayer::default()
                }
            })
            .drop_shadow_value(
                outline,
                Shadow {
                    radius: Dp(SHADOW_RADIUS),
                    alpha: SHADOW_ALPHA,
                    ..Shadow::default()
                },
            );
        match lift {
            Lift::Content(_) => Box(preview.size(laid), BoxSpec::default(), move || {
                content.show();
            }),
            // The clip sits inside the shadow, which it would cut away.
            Lift::Preview(preview_content) => Box(
                preview.report_size_state(preview_size),
                BoxSpec::default(),
                move || {
                    let preview_content = Rc::clone(&preview_content);
                    Box(
                        Modifier::empty().graphics_layer_value(GraphicsLayer {
                            shape: outline,
                            clip: true,
                            ..GraphicsLayer::default()
                        }),
                        BoxSpec::default(),
                        move || preview_content(),
                    );
                },
            ),
        };
    });
}
