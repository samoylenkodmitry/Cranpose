// The fields of the color panel, where a person types a number or a hex code.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{SideEffect, remember};
use cranpose_foundation::text::{
    InputTransformation, OutputTransformation, TextFieldLineLimits, TextFieldState,
};
use cranpose_macros::composable;
use cranpose_ui::{
    Alignment, KeyboardOptions, KeyboardType, Modifier, Size,
    text::{FontWeight, TextAlign},
    widgets::{BasicTextFieldDecorated, BasicTextFieldOptions, Box, BoxSpec, CaretHandle},
};
use cranpose_ui_graphics::{Brush, CornerRadii};

use crate::theme::{liquid_colors, liquid_typography};

const HEIGHT: f32 = 36.0;
const WIDTH: f32 = 76.0;
const HEX_WIDTH: f32 = 100.0;
const INSET: f32 = 8.0;

// How a field writes its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Notation {
    // A level from 0 to 255.
    Level,
    // A share from 0 to 100.
    Percent,
    // Six hexadecimal digits.
    Hex,
}

impl Notation {
    fn write(self, value: u32) -> String {
        match self {
            Self::Level | Self::Percent => value.to_string(),
            Self::Hex => format!("{value:06X}"),
        }
    }

    // The value of `text`, or nothing while it holds none.
    fn read(self, text: &str) -> Option<u32> {
        match self {
            Self::Level | Self::Percent => text
                .parse()
                .ok()
                .map(|value: u32| value.min(self.largest())),
            Self::Hex if text.len() == 6 => u32::from_str_radix(text, 16).ok(),
            Self::Hex => None,
        }
    }

    fn accepts(self, text: &str) -> bool {
        match self {
            Self::Level | Self::Percent => {
                text.len() <= 3 && text.bytes().all(|byte| byte.is_ascii_digit())
            }
            Self::Hex => text.len() <= 6 && text.bytes().all(|byte| byte.is_ascii_hexdigit()),
        }
    }

    pub(super) fn largest(self) -> u32 {
        match self {
            Self::Level => 255,
            Self::Percent => 100,
            Self::Hex => 0xFF_FFFF,
        }
    }

    fn width(self) -> f32 {
        match self {
            Self::Level | Self::Percent => WIDTH,
            Self::Hex => HEX_WIDTH,
        }
    }

    fn keyboard(self) -> KeyboardType {
        match self {
            Self::Level | Self::Percent => KeyboardType::Number,
            Self::Hex => KeyboardType::Ascii,
        }
    }
}

// What a field last showed: a new value rewrites its text, a new text gives
// its value to the app.
struct Shown {
    value: Cell<u32>,
    text: RefCell<String>,
}

impl Shown {
    fn sync(&self, state: TextFieldState, notation: Notation, value: u32, on_change: &dyn Fn(u32)) {
        let text = state.text();
        if self.value.replace(value) != value {
            if notation.read(&text) != Some(value) {
                self.write(state, notation, value);
                return;
            }
        } else if *self.text.borrow() != text
            && let Some(next) = notation.read(&text)
            && next != value
        {
            on_change(next);
        }
        *self.text.borrow_mut() = text;
    }

    fn write(&self, state: TextFieldState, notation: Notation, value: u32) {
        let text = notation.write(value);
        state.set_text(text.clone());
        *self.text.borrow_mut() = text;
    }
}

#[composable(no_skip)]
pub(super) fn ColorField(
    label: String,
    notation: Notation,
    value: u32,
    on_change: Rc<dyn Fn(u32)>,
) {
    let field = remember(move || TextFieldState::new(notation.write(value))).with(|field| *field);
    let shown = remember(move || {
        Rc::new(Shown {
            value: Cell::new(value),
            text: RefCell::new(notation.write(value)),
        })
    })
    .with(Rc::clone);
    // A composition for each new text gives it to the app.
    field.text_revision();
    let synced = Rc::clone(&shown);
    SideEffect(move || synced.sync(field, notation, value, on_change.as_ref()));

    let input = remember(move || {
        InputTransformation::by_value(move |before, after| {
            let after_upper = after.to_ascii_uppercase();
            if notation.accepts(&after_upper) {
                (after_upper != after).then_some(after_upper)
            } else {
                Some(before.to_owned())
            }
        })
    })
    .with(Clone::clone);
    let output =
        remember(|| OutputTransformation::new(|text, changes| changes.insert(text.len(), "%")))
            .with(Clone::clone);
    let face = liquid_colors().surface;
    let mut text_style = liquid_typography().body;
    text_style.span_style.color = Some(liquid_colors().label);
    text_style.span_style.font_weight = Some(FontWeight::MEDIUM);
    text_style.paragraph_style.text_align = TextAlign::Center;
    BasicTextFieldDecorated(
        field,
        Modifier::empty()
            .size(Size::new(notation.width(), HEIGHT))
            .draw_behind(move |scope| {
                scope.draw_round_rect(Brush::solid(face), CornerRadii::uniform(HEIGHT * 0.5));
            })
            .padding_symmetric(INSET, 0.0)
            .on_focus_changed(move |focus| {
                if !focus.is_focused() {
                    shown.write(field, notation, shown.value.get());
                }
            })
            .content_description(label),
        BasicTextFieldOptions {
            text_style,
            line_limits: TextFieldLineLimits::SingleLine,
            caret_handle: CaretHandle::Hidden,
            keyboard_options: KeyboardOptions {
                keyboard_type: notation.keyboard(),
                ..KeyboardOptions::default()
            },
            input_transformation: Some(input),
            output_transformation: (notation == Notation::Percent).then_some(output),
            ..BasicTextFieldOptions::default()
        },
        |inner| {
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::default().content_alignment(Alignment::CENTER),
                move || {
                    inner.inner_text_field();
                },
            );
        },
    );
}
