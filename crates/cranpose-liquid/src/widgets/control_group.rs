use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_animation::{Animatable, AnimationSpec, AnimationType};
use cranpose_core::{State, derivedStateOf, remember, with_current_composer};
use cranpose_macros::composable;
use cranpose_ui::{
    Modifier, VerticalAlignment, rememberMutableInteractionSource,
    text::{FontWeight, TextStyle},
    widgets::{Row, RowSpec},
};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, Rect};

use super::label_button::LabelButton;
use crate::{
    theme::{liquid_colors, liquid_typography},
    widgets::content_scope::ScopeContent,
};

// The iOS 27 control group, measured on the simulator at 3x: a capsule 32
// points tall in the tertiary fill, split into equal parts with no divider,
// each part's label centered in the footnote font and the label color.
const HEIGHT: f32 = 32.0;

// A press shows the pill of a segmented control in the part under the finger
// for 200 ms, then nothing, also while the finger stays. The pill fades in and
// grows from 0.9 times its size by a spring without a bounce of the same 200 ms.
// The label of the part is semibold under it.
const PILL_MS: u64 = 200;
const PILL_RATE: f32 = std::f32::consts::TAU / 0.2;
const PILL_INSET: f32 = 2.0;
const PILL_START: f32 = 0.9;
const PILL_LIGHT: Color = Color::WHITE;
const PILL_DARK: Color = Color::from_rgb_u8(91, 91, 94);

/// The scope a [`LiquidControlGroup`]'s buttons are declared in, left to
/// right.
pub struct LiquidControlGroupScope {
    buttons: ScopeContent<ControlGroupButton>,
}

impl LiquidControlGroupScope {
    /// A button reading `label` that runs `on_click` when tapped.
    pub fn button(&self, label: impl Into<String>, on_click: impl Fn() + 'static) {
        self.buttons.push(ControlGroupButton {
            label: label.into(),
            on_click: Rc::new(on_click),
        });
    }
}

struct ControlGroupButton {
    label: String,
    on_click: Rc<dyn Fn()>,
}

/// Buttons joined in one capsule, each taking an equal share of its width.
/// Readers hear each as a button with its label.
///
/// SwiftUI's `ControlGroup` outside a toolbar or menu.
#[composable]
pub fn LiquidControlGroup(modifier: Modifier, content: impl FnOnce(&LiquidControlGroupScope)) {
    // Only this shell is generic, so every call site shares the body below.
    ControlGroupCapsule(
        modifier,
        ScopeContent::collect(|buttons| LiquidControlGroupScope { buttons }, content),
    );
}

// The capsule and its buttons.
#[composable(no_skip)]
fn ControlGroupCapsule(modifier: Modifier, buttons: Vec<ControlGroupButton>) {
    let colors = liquid_colors();
    let mut style = liquid_typography().footnote;
    style.span_style.color = Some(colors.label);
    let fill = colors.tertiary_fill;
    Row(
        modifier.height(HEIGHT).draw_behind(move |scope| {
            scope.draw_round_rect(Brush::solid(fill), CornerRadii::uniform(HEIGHT * 0.5));
        }),
        RowSpec::default().vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            for button in &buttons {
                GroupButton(
                    Modifier::empty().weight(1.0).fill_max_height(),
                    button,
                    style.clone(),
                );
            }
        },
    );
}

// One part of the group with the pill of its press.
#[composable(no_skip)]
fn GroupButton(modifier: Modifier, button: &ControlGroupButton, mut style: TextStyle) {
    let interaction = rememberMutableInteractionSource();
    let time = rememberPillTime(interaction.collectIsPressedAsState().get());
    if derivedStateOf(move || is_shown(time.get())).get() {
        style.span_style.font_weight = Some(FontWeight::SEMI_BOLD);
    }
    let pill = if liquid_colors().is_dark {
        PILL_DARK
    } else {
        PILL_LIGHT
    };
    let on_click = Rc::clone(&button.on_click);
    LabelButton(
        modifier
            .press_interaction_source(interaction)
            .draw_behind(move |scope| {
                let time = time.get();
                if !is_shown(time) {
                    return;
                }
                let along = PILL_RATE * time * PILL_MS as f32 / 1000.0;
                let share = 1.0 - (1.0 + along) * (-along).exp();
                let scale = PILL_START + (1.0 - PILL_START) * share;
                let size = scope.size();
                let width = (size.width - 2.0 * PILL_INSET) * scale;
                let height = (size.height - 2.0 * PILL_INSET) * scale;
                scope.draw_round_rect_at(
                    Rect {
                        x: (size.width - width) * 0.5,
                        y: (size.height - height) * 0.5,
                        width,
                        height,
                    },
                    Brush::solid(pill.with_alpha(share)),
                    CornerRadii::uniform(height * 0.5),
                );
            }),
        &button.label,
        style,
        move || on_click(),
    );
}

fn is_shown(time: f32) -> bool {
    time > 0.0 && time < 1.0
}

// The share of the pill's time that passed since the last press.
#[composable(no_skip)]
fn rememberPillTime(pressed: bool) -> State<f32> {
    let pill = remember(|| {
        let runtime = with_current_composer(|composer| composer.runtime_handle());
        Rc::new(PillTime {
            pressed: Cell::new(false),
            time: RefCell::new(Animatable::new(0.0, runtime)),
        })
    })
    .with(Rc::clone);
    let mut time = pill.time.borrow_mut();
    if pressed && !pill.pressed.replace(pressed) {
        time.snapTo(0.0);
        time.animateTo(1.0, AnimationType::Tween(AnimationSpec::linear(PILL_MS)));
    }
    pill.pressed.set(pressed);
    time.state()
}

struct PillTime {
    pressed: Cell<bool>,
    time: RefCell<Animatable<f32>>,
}
