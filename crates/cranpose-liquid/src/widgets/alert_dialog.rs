use std::rc::Rc;

use cranpose_animation::{AnimationType, Easing, animateColorAsState, spring, tween};
use cranpose_macros::composable;
use cranpose_ui::{
    Modifier, VerticalAlignment, rememberMutableInteractionSource,
    text::{FontWeight, TextStyle},
    widgets::{
        Column, ColumnSpec, DialogSpec, DialogWithFadingScrim, DismissReason, Row, RowSpec, Text,
    },
};
use cranpose_ui_graphics::{BlendMode, Brush, Color, CornerRadii, GraphicsLayer};
use cranpose_ui_layout::LinearArrangement;

use super::{
    card_motion::{CardGoal, CardMotion, rememberCardMotion},
    glass_surface::dialog_material,
    label_button::LabelButton,
    vibrant_ink::destructive_ink,
};
use crate::{
    material::LiquidModifierExt,
    theme::{liquid_colors, liquid_typography},
    widgets::content_scope::ScopeContent,
};

// The alert of iOS 27.2, measured on the simulator at 3x: the window dims with
// black at 20% in light mode and 48% in dark mode; a card of the menu's glass,
// 320 points wide with corners of 34, holds the semibold title and the
// message, its lines 20 points apart, 30 points in from its sides, then
// capsules 48 points tall, 8 apart and 16 in from the card's sides and bottom.
const SCRIM_LIGHT: f32 = 0.2;
const SCRIM_DARK: f32 = 0.48;
const CARD_WIDTH: f32 = 320.0;
const CARD_RADIUS: f32 = 34.0;
const BUTTON_INSET: f32 = 16.0;
const TEXT_INSET: f32 = 30.0 - BUTTON_INSET;
const TOP_PADDING: f32 = 65.0 / 3.0;
const MESSAGE_GAP: f32 = 7.0;
const MESSAGE_LINE: f32 = 20.0;
const BUTTONS_GAP: f32 = 21.0;
const BUTTON_HEIGHT: f32 = 48.0;
const BUTTON_SPACING: f32 = 8.0;
// What a capsule reads over a white and a black screen, which its ink takes in.
const FACE_LIGHT: f32 = 0.86;
const FACE_DARK: f32 = 0.24;
// The card comes from a fifth more than its size and goes at its size. It is
// as opaque as the scrim is dark, on UIKit's spring for alerts.
const FIRST_SCALE: f32 = 1.2;
const MOTION_STIFFNESS: f32 = 522.35;
// A capsule takes 14% of the light of a light face and adds 28 levels to a dark
// one, over any backdrop. Under a finger it does a part of that.
const FILL_LIGHT: Color = Color::from_rgba_u8(0, 0, 0, 35);
const FILL_DARK: Color = Color::from_rgba_u8(255, 255, 255, 28);
const PRESSED_LIGHT: Color = Color::from_rgba_u8(0, 0, 0, 13);
const PRESSED_DARK: Color = Color::from_rgba_u8(255, 255, 255, 14);
const PRESS_MS: u64 = 90;

fn motion() -> AnimationType {
    spring(1.0, MOTION_STIFFNESS)
}

/// What an action of a [`LiquidAlertDialog`] does, which sets its color and
/// its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiquidAlertRole {
    /// An ordinary action, in the accent color.
    Default,
    /// The action that backs out, in the accent color. Of two actions it sits
    /// on the left; the back gesture runs it.
    Cancel,
    /// An action that destroys data, in the destructive color.
    Destructive,
}

/// The scope a [`LiquidAlertDialog`]'s actions are declared in.
pub struct LiquidAlertScope {
    actions: ScopeContent<AlertAction>,
}

impl LiquidAlertScope {
    /// An action reading `label` in the look of `role` that runs `on_click`
    /// and closes the alert.
    pub fn action(
        &self,
        label: impl Into<String>,
        role: LiquidAlertRole,
        on_click: impl Fn() + 'static,
    ) {
        self.actions.push(AlertAction {
            label: label.into(),
            role,
            on_click: Rc::new(on_click),
        });
    }
}

pub(super) struct AlertAction {
    label: String,
    pub(super) role: LiquidAlertRole,
    pub(super) on_click: Rc<dyn Fn()>,
}

// The actions declared in `actions`, in their order.
pub(super) fn collect_actions(actions: impl FnOnce(&LiquidAlertScope)) -> Vec<AlertAction> {
    ScopeContent::collect(|actions| LiquidAlertScope { actions }, actions)
}

/// A modal alert while `presented`: `title`, `text` under it, then the actions
/// declared in `actions`. The card shrinks into its place as it appears and
/// fades out where it stands. Two actions sit side by side with the cancel
/// action on the left; any other number stacks. A tap outside does nothing; the
/// back gesture runs the cancel action. Every action calls `on_dismiss_request`
/// after its own, as the alert closes.
///
/// UIKit's `UIAlertController` with the alert style and SwiftUI's `alert`;
/// Compose's `AlertDialog`.
#[composable]
pub fn LiquidAlertDialog(
    presented: bool,
    on_dismiss_request: impl Fn() + 'static,
    title: &str,
    text: &str,
    actions: impl FnOnce(&LiquidAlertScope),
) {
    // Only this shell is generic, so every call site shares the body below.
    if let Some(motion) = rememberCardMotion(if presented {
        CardGoal::Shown(motion())
    } else {
        CardGoal::Gone(motion())
    }) {
        let (actions, on_dismiss) = take_input(
            motion,
            collect_actions(actions),
            Rc::new(on_dismiss_request),
        );
        AlertCard(
            motion,
            on_dismiss,
            title.to_owned(),
            text.to_owned(),
            actions,
        );
    }
}

// The actions of a card and its dismissal, which run nothing while the card is
// on its way out: the choice is made then.
pub(super) fn take_input(
    motion: CardMotion,
    mut actions: Vec<AlertAction>,
    on_dismiss: Rc<dyn Fn()>,
) -> (Vec<AlertAction>, Rc<dyn Fn()>) {
    if !motion.closing {
        return (actions, on_dismiss);
    }
    let nothing: Rc<dyn Fn()> = Rc::new(|| {});
    for action in &mut actions {
        action.on_click = Rc::clone(&nothing);
    }
    (actions, nothing)
}

// The black over the screen behind a modal dialog or a context menu.
pub(super) fn modal_dim() -> f32 {
    if liquid_colors().is_dark {
        SCRIM_DARK
    } else {
        SCRIM_LIGHT
    }
}

// The dialog, its card and the actions.
#[composable(no_skip)]
fn AlertCard(
    CardMotion { shown, closing }: CardMotion,
    on_dismiss: Rc<dyn Fn()>,
    title: String,
    text: String,
    actions: Vec<AlertAction>,
) {
    let mut actions = actions;
    if actions.len() == 2 && actions[1].role == LiquidAlertRole::Cancel {
        actions.swap(0, 1);
    }
    let actions = Rc::new(actions);
    let back = {
        let actions = Rc::clone(&actions);
        let on_dismiss = Rc::clone(&on_dismiss);
        move |reason: DismissReason| {
            if reason == DismissReason::BackRequested {
                if let Some(cancel) = actions
                    .iter()
                    .find(|action| action.role == LiquidAlertRole::Cancel)
                {
                    (cancel.on_click)();
                }
                on_dismiss();
            }
        }
    };
    let spec = DialogSpec {
        dismiss_on_outside_tap: false,
        ..DialogSpec::default()
    };
    DialogWithFadingScrim(
        spec,
        Color::BLACK.with_alpha(modal_dim()),
        move || shown.value(),
        back,
        move || {
            let (title_style, text_style) = text_styles();
            let face = Modifier::empty()
                .graphics_layer(move || {
                    let shown = shown.value();
                    let grown = if closing { 0.0 } else { 1.0 - shown };
                    GraphicsLayer {
                        alpha: shown.clamp(0.0, 1.0),
                        scale: 1.0 + (FIRST_SCALE - 1.0) * grown,
                        ..GraphicsLayer::default()
                    }
                })
                .width(CARD_WIDTH)
                .glass_effect(dialog_material(liquid_colors().label, CARD_RADIUS));
            let (title, text) = (title.clone(), text.clone());
            let (actions, on_dismiss) = (Rc::clone(&actions), Rc::clone(&on_dismiss));
            Column(
                face.padding_each(BUTTON_INSET, TOP_PADDING, BUTTON_INSET, BUTTON_INSET),
                ColumnSpec::default(),
                move || {
                    let text_padding =
                        Modifier::empty().padding_each(TEXT_INSET, 0.0, TEXT_INSET, 0.0);
                    Text(title.clone(), text_padding.clone(), title_style.clone());
                    Text(
                        text.clone(),
                        text_padding.padding_each(0.0, MESSAGE_GAP, 0.0, BUTTONS_GAP),
                        text_style.clone(),
                    );
                    AlertActions(&actions, &on_dismiss);
                },
            );
        },
    );
}

// The title's and the message's styles: the semibold headline in the label
// color over the subheadline in the secondary color, its lines 20 points
// apart.
pub(super) fn text_styles() -> (TextStyle, TextStyle) {
    let colors = liquid_colors();
    let typography = liquid_typography();
    let mut title_style = typography.headline.clone();
    title_style.span_style.color = Some(colors.label);
    let mut text_style = typography.subheadline;
    text_style.span_style.color = Some(colors.secondary_label);
    text_style.paragraph_style.line_height = cranpose_ui::text::TextUnit::Sp(MESSAGE_LINE);
    (title_style, text_style)
}

// The actions: side by side when there are two, else stacked.
#[composable(no_skip)]
fn AlertActions(actions: &Rc<Vec<AlertAction>>, on_dismiss: &Rc<dyn Fn()>) {
    if actions.len() != 2 {
        StackedActions(actions, on_dismiss);
        return;
    }
    let (actions, on_dismiss) = (Rc::clone(actions), Rc::clone(on_dismiss));
    Row(
        Modifier::empty().fill_max_width(),
        RowSpec::default()
            .horizontal_arrangement(LinearArrangement::spaced_by(BUTTON_SPACING))
            .vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            for index in 0..actions.len() {
                AlertButton(Modifier::empty().weight(1.0), &actions, index, &on_dismiss);
            }
        },
    );
}

// The actions stacked, each the card's width.
#[composable(no_skip)]
pub(super) fn StackedActions(actions: &Rc<Vec<AlertAction>>, on_dismiss: &Rc<dyn Fn()>) {
    let (actions, on_dismiss) = (Rc::clone(actions), Rc::clone(on_dismiss));
    Column(
        Modifier::empty().fill_max_width(),
        ColumnSpec::default().vertical_arrangement(LinearArrangement::spaced_by(BUTTON_SPACING)),
        move || {
            for index in 0..actions.len() {
                AlertButton(
                    Modifier::empty().fill_max_width(),
                    &actions,
                    index,
                    &on_dismiss,
                );
            }
        },
    );
}

// One action's capsule: its label in the color of its role over a fill that
// changes under the finger.
#[composable(no_skip)]
pub(super) fn AlertButton(
    modifier: Modifier,
    actions: &Rc<Vec<AlertAction>>,
    index: usize,
    on_dismiss: &Rc<dyn Fn()>,
) {
    let Some(action) = actions.get(index) else {
        return;
    };
    let colors = liquid_colors();
    let mut style = liquid_typography().body;
    style.span_style.font_weight = Some(FontWeight::MEDIUM);
    style.span_style.color = Some(match action.role {
        LiquidAlertRole::Destructive => destructive_ink(
            &colors,
            if colors.is_dark {
                FACE_DARK
            } else {
                FACE_LIGHT
            },
        ),
        LiquidAlertRole::Default | LiquidAlertRole::Cancel => colors.accent,
    });
    let interaction = rememberMutableInteractionSource();
    let pressed = interaction.collectIsPressedAsState().get();
    let (fill, blend) = match (pressed, colors.is_dark) {
        (false, false) => (FILL_LIGHT, BlendMode::SrcOver),
        (true, false) => (PRESSED_LIGHT, BlendMode::SrcOver),
        (false, true) => (FILL_DARK, BlendMode::Plus),
        (true, true) => (PRESSED_DARK, BlendMode::Plus),
    };
    let press = tween(PRESS_MS, Easing::EaseInOut);
    let fill = animateColorAsState(fill, press, "liquid-alert-press");
    let (on_click, on_dismiss) = (Rc::clone(&action.on_click), Rc::clone(on_dismiss));
    LabelButton(
        modifier
            .height(BUTTON_HEIGHT)
            .press_interaction_source(interaction)
            .draw_behind(move |scope| {
                scope.draw_round_rect_blend(
                    Brush::solid(fill.value()),
                    CornerRadii::uniform(BUTTON_HEIGHT * 0.5),
                    blend,
                );
            }),
        &action.label,
        style,
        move || {
            on_click();
            on_dismiss();
        },
    );
}
