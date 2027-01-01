//! A sheet that picks a color from a grid, a spectrum or sliders, as SwiftUI's
//! `ColorPicker` shows it.

use std::rc::Rc;

use cranpose_core::{MutableState, mutableStateOf, remember, with_key};
use cranpose_macros::composable;
use cranpose_ui::{
    Alignment, Indication, Modifier, SemanticsWidgetRole, Size, UiString, VerticalAlignment,
    rememberScrollState,
    text::FontWeight,
    widgets::{Box, BoxSpec, Column, ColumnSpec, FlowRow, FlowSpec, Row, RowSpec, Spacer, Text},
    window_insets,
};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, DrawScope, Point, Rect, Stroke};

use super::{
    GlassButtonSpec, GlassIconButton, LiquidContextMenu, LiquidMenuItem, LiquidModalBottomSheet,
    LiquidSegmentedControl,
    color_field::{ColorField, Notation},
    color_plane::{self, ColorGrid, ColorSpectrum},
    color_slider::{ColorSlider, Track},
    color_space::{channels, color_of, hex_code, rgb_of, whole},
    rememberLiquidSheetState,
};
use crate::{
    icons,
    material::LiquidShape,
    theme::{liquid_colors, liquid_typography},
};

// The panel of the iOS 27.2 color well, measured on the simulator at 3x and
// divided by the 0.96 at which a floating sheet draws its content.
const MARGIN: f32 = 16.0;
const BUTTON: f32 = 44.0;
// The cross of the button that closes the panel: 17.4 points across, its
// strokes 2.2 thick with round ends.
const CROSS: &str = "M12 10.3L19.42 2.88A1.2 1.2 0 0 1 21.12 4.58L13.7 12L21.12 19.42A1.2 1.2 0 0 1 19.42 21.12L12 13.7L4.58 21.12A1.2 1.2 0 0 1 2.88 19.42L10.3 12L2.88 4.58A1.2 1.2 0 0 1 4.58 2.88z";
const LABEL_GAP: f32 = 5.4;
const TAB_GAP: f32 = 15.0;
// The dark panel's labels take this share of the secondary label's opacity.
const DARK_LABEL: f32 = 0.63;
const FIELD_GAP: f32 = 16.0;
const SLIDER_GAP: f32 = 17.9;
const HEX_GAP: f32 = 32.0;
// The sliders begin this far above the top of the grid.
const SLIDERS_RISE: f32 = 0.5;
const HAIRLINE: f32 = 1.0 / 3.0;
const PREVIEW: f32 = 78.0;
const PREVIEW_CORNER: f32 = 18.0;
const PREVIEW_GAP: f32 = 19.0;
const SWATCH: f32 = 30.0;
const SWATCH_GAP: f32 = 18.0;
const SWATCH_RING: f32 = 2.8;
const SWATCH_CORE: f32 = 9.0;
const PLUS_LENGTH: f32 = 14.1;
const PLUS_WIDTH: f32 = 2.4;
// The button that adds a swatch keeps its grays in both themes.
const PLUS_DISC: Color = Color(217.0 / 255.0, 217.0 / 255.0, 217.0 / 255.0, 1.0);
const PLUS_SIGN: Color = Color(74.0 / 255.0, 74.0 / 255.0, 74.0 / 255.0, 1.0);
const SWATCHES: [u32; 5] = [0x000000, 0x0161FD, 0x32C759, 0xFFCC02, 0xFF3A30];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Grid,
    Spectrum,
    Sliders,
}

const PAGES: [(Page, UiString); 3] = [
    (Page::Grid, UiString::ColorGrid),
    (Page::Spectrum, UiString::ColorSpectrum),
    (Page::Sliders, UiString::ColorSliders),
];

/// The page and the saved colors of a [`LiquidColorPickerSheet`].
#[derive(Clone, Copy, PartialEq)]
pub struct LiquidColorPickerState {
    page: MutableState<Page>,
    swatches: MutableState<Rc<[Color]>>,
}

impl LiquidColorPickerState {
    /// The colors in the row at the bottom, where a person adds the picked
    /// color. An app that keeps them between launches stores these.
    pub fn swatches(&self) -> Vec<Color> {
        self.swatches.get().to_vec()
    }

    /// Shows `swatches` in the row at the bottom. Colors with the same hex code
    /// and opacity are one swatch, the first of them.
    pub fn set_swatches(&self, swatches: impl IntoIterator<Item = Color>) {
        let mut row: Vec<Color> = Vec::new();
        for color in swatches {
            if !row.iter().any(|&swatch| levels(swatch) == levels(color)) {
                row.push(color);
            }
        }
        self.swatches.set(row.into());
    }

    fn add(&self, color: Color) {
        let swatches = self.swatches.get_non_reactive();
        self.set_swatches(swatches.iter().copied().chain([color]));
    }

    fn remove(&self, color: Color) {
        let swatches = self.swatches.get_non_reactive();
        self.set_swatches(swatches.iter().copied().filter(|&swatch| swatch != color));
    }
}

/// Remembers the state of a color picker, which starts with the grid and the
/// five swatches of iOS: black, blue, green, yellow and red.
#[composable]
pub fn rememberLiquidColorPickerState() -> LiquidColorPickerState {
    remember(|| LiquidColorPickerState {
        page: mutableStateOf(Page::Grid),
        swatches: mutableStateOf(SWATCHES.map(color_of).into_iter().collect()),
    })
    .with(|state| *state)
}

/// The options of a [`LiquidColorPickerSheet`].
#[derive(Clone, Debug, PartialEq)]
pub struct LiquidColorPickerSpec {
    /// The title above the picker, "Color" in the language of the person when
    /// absent.
    pub title: Option<String>,
    /// Whether the picker shows the slider for the color's opacity. SwiftUI's
    /// `supportsOpacity`.
    pub supports_opacity: bool,
}

impl Default for LiquidColorPickerSpec {
    fn default() -> Self {
        Self {
            title: None,
            supports_opacity: true,
        }
    }
}

/// A sheet that picks a color from a grid, a spectrum or red, green and blue
/// sliders, with a field for the hex code, the opacity and a row of swatches.
///
/// Show it while the app's flag is set, which a
/// [`LiquidColorWell`](super::LiquidColorWell) sets in its `on_click`, and
/// clear the flag in `on_dismiss`. `on_color_change` gets each color while a
/// finger moves over the picker; the app stores it and passes it back as
/// `color`. A long press on a swatch offers to delete it.
///
/// SwiftUI's `ColorPicker` as it sits open and UIKit's
/// `UIColorPickerViewController`, without the eyedropper, which reads colors
/// of other apps from the screen.
///
/// ```rust,ignore
/// let picker = rememberLiquidColorPickerState();
/// LiquidColorWell(Modifier::empty(), "Card color", color.get(), move || open.set(true));
/// if open.get() {
///     LiquidColorPickerSheet(
///         picker,
///         color.get(),
///         LiquidColorPickerSpec::default(),
///         move |next| color.set(next),
///         move || open.set(false),
///     );
/// }
/// ```
#[composable]
pub fn LiquidColorPickerSheet(
    state: LiquidColorPickerState,
    color: Color,
    spec: LiquidColorPickerSpec,
    on_color_change: impl Fn(Color) + 'static,
    on_dismiss: impl Fn() + 'static,
) {
    let on_color_change: Rc<dyn Fn(Color)> = Rc::new(on_color_change);
    let sheet = rememberLiquidSheetState(true);
    let closing = sheet.clone();
    LiquidModalBottomSheet(sheet, on_dismiss, move || {
        let picker = Picker {
            state,
            color,
            on_change: Rc::clone(&on_color_change),
        };
        let spec = spec.clone();
        let closing = closing.clone();
        let line = Modifier::empty()
            .fill_max_width()
            .padding_symmetric(MARGIN, 0.0);
        Column(
            Modifier::empty().fill_max_width(),
            ColumnSpec::default(),
            move || {
                let closing = closing.clone();
                let (title, page) = (spec.title.clone(), picker.state.page);
                Column(line.clone(), ColumnSpec::default(), move || {
                    let closing = closing.clone();
                    Header(title.clone(), Rc::new(move || closing.hide()));
                    Tabs(page);
                });
                Controls(line.clone(), picker.clone(), spec.supports_opacity);
            },
        );
    });
}

// All below the tabs. It scrolls in a window that is too low for it.
#[composable(no_skip)]
fn Controls(line: Modifier, picker: Picker, has_opacity: bool) {
    let scroll = rememberScrollState!(0.0);
    // The home indicator of iOS leaves this room below the swatches.
    let low = (MARGIN - window_insets().combined().bottom).max(0.0);
    let modifier = Modifier::empty()
        .weight_with_fill(1.0, false)
        .vertical_scroll(scroll, false)
        .then(line)
        .padding_each(0.0, TAB_GAP, 0.0, low);
    Column(modifier, ColumnSpec::default(), move || {
        PageControls(picker.clone());
        if has_opacity {
            Spacer(Modifier::empty().height(SLIDER_GAP));
            LabeledSlider(UiString::Opacity.resolve(), picker.opacity());
        }
        Spacer(Modifier::empty().height(21.7));
        Swatches(picker.clone());
    });
}

#[composable(no_skip)]
fn Header(title: Option<String>, on_close: Rc<dyn Fn()>) {
    let title = title.unwrap_or_else(|| UiString::Color.resolve());
    let close = UiString::Close.resolve();
    let mut style = liquid_typography().headline;
    style.span_style.color = Some(liquid_colors().label);
    Box(
        Modifier::empty().fill_max_width().height(BUTTON),
        BoxSpec::default().content_alignment(Alignment::CENTER),
        move || {
            Text(title.clone(), Modifier::empty(), style.clone());
            let on_close = Rc::clone(&on_close);
            let close = close.clone();
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::default(),
                move || {
                    let on_close = Rc::clone(&on_close);
                    GlassIconButton(
                        Modifier::empty().content_description(close.clone()),
                        GlassButtonSpec::default(),
                        BUTTON,
                        move || on_close(),
                        CROSS,
                    );
                },
            );
        },
    );
    Spacer(Modifier::empty().height(10.0));
}

// The picker's state, the app's color and where a new one goes.
#[derive(Clone)]
struct Picker {
    state: LiquidColorPickerState,
    color: Color,
    on_change: Rc<dyn Fn(Color)>,
}

impl Picker {
    // Gives the app a color that keeps the opacity.
    fn pick(&self) -> Rc<dyn Fn(Color)> {
        let (on_change, opacity) = (Rc::clone(&self.on_change), self.color.a());
        Rc::new(move |color: Color| on_change(color.with_alpha(opacity)))
    }

    fn channel(&self, channel: Channel) -> LabeledValue {
        let solid = self.color.with_alpha(1.0);
        let value = channels(solid)[channel as usize];
        let on_change = self.pick();
        LabeledValue {
            track: Track {
                from: channel.set(solid, 0.0),
                to: channel.set(solid, 1.0),
            },
            shown: solid,
            value,
            notation: Notation::Level,
            on_change: Rc::new(move |value| on_change(channel.set(solid, value))),
        }
    }

    fn opacity(&self) -> LabeledValue {
        let color = self.color;
        let on_change = Rc::clone(&self.on_change);
        LabeledValue {
            track: Track {
                from: color.with_alpha(0.0),
                to: color.with_alpha(1.0),
            },
            shown: color.with_alpha(1.0),
            value: color.a(),
            notation: Notation::Percent,
            on_change: Rc::new(move |opacity| on_change(color.with_alpha(opacity))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    Red,
    Green,
    Blue,
}

impl Channel {
    fn set(self, color: Color, value: f32) -> Color {
        let mut values = channels(color);
        values[self as usize] = value;
        let [r, g, b] = values;
        Color::rgb(r, g, b)
    }
}

#[composable]
fn Tabs(page: MutableState<Page>) {
    let shown = PAGES
        .iter()
        .position(|&(candidate, _)| candidate == page.get())
        .unwrap_or_default();
    LiquidSegmentedControl(
        Modifier::empty().fill_max_width(),
        shown,
        move |index| page.set(PAGES[index].0),
        |scope| {
            for (_, name) in PAGES {
                scope.segment(name.resolve());
            }
        },
    );
}

#[composable(no_skip)]
fn PageControls(picker: Picker) {
    let page = picker.state.page.get();
    Box(
        Modifier::empty()
            .fill_max_width()
            .height(color_plane::HEIGHT),
        BoxSpec::default(),
        move || match page {
            Page::Grid => ColorGrid(picker.color, picker.pick()),
            Page::Spectrum => ColorSpectrum(picker.color, picker.pick()),
            Page::Sliders => Sliders(picker.clone()),
        },
    );
}

#[composable(no_skip)]
fn Sliders(picker: Picker) {
    Column(
        Modifier::empty().offset(0.0, -SLIDERS_RISE),
        ColumnSpec::default(),
        move || {
            for (channel, name) in [
                (Channel::Red, UiString::Red),
                (Channel::Green, UiString::Green),
                (Channel::Blue, UiString::Blue),
            ] {
                LabeledSlider(name.resolve(), picker.channel(channel));
                Spacer(Modifier::empty().height(SLIDER_GAP));
            }
            Spacer(Modifier::empty().height(HEX_GAP - SLIDER_GAP));
            HexCode(rgb_of(picker.color), picker.pick());
        },
    );
}

// What one slider and its field show.
#[derive(Clone)]
struct LabeledValue {
    track: Track,
    shown: Color,
    value: f32,
    notation: Notation,
    on_change: Rc<dyn Fn(f32)>,
}

// A capital label over a slider and its field.
#[composable(no_skip)]
fn LabeledSlider(name: String, value: LabeledValue) {
    let colors = liquid_colors();
    let mut ink = colors.secondary_label;
    if colors.is_dark {
        ink = ink.with_alpha(ink.a() * DARK_LABEL);
    }
    let mut style = liquid_typography().footnote;
    style.span_style.color = Some(ink);
    style.span_style.font_weight = Some(FontWeight::SEMI_BOLD);
    Text(
        name.to_uppercase(),
        Modifier::empty()
            .hide_from_accessibility()
            .padding_each(0.0, 0.0, 0.0, LABEL_GAP),
        style,
    );
    Row(
        Modifier::empty().fill_max_width(),
        RowSpec::default().vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            let LabeledValue {
                track,
                shown,
                value,
                notation,
                on_change,
            } = value.clone();
            ColorSlider(
                Modifier::empty().weight(1.0),
                name.clone(),
                track,
                shown,
                value,
                Rc::clone(&on_change),
            );
            Spacer(Modifier::empty().width(FIELD_GAP));
            let largest = notation.largest();
            ColorField(
                name.clone(),
                notation,
                whole(value, largest),
                Rc::new(move |value| on_change(value as f32 / largest as f32)),
            );
        },
    );
}

#[composable(no_skip)]
fn HexCode(rgb: u32, on_pick: Rc<dyn Fn(Color)>) {
    let mut style = liquid_typography().body;
    style.span_style.color = Some(liquid_colors().secondary_label);
    let name = UiString::HexColor.resolve();
    Row(
        Modifier::empty().fill_max_width(),
        RowSpec::default().vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            Spacer(Modifier::empty().weight(1.0));
            Text(
                name.clone(),
                Modifier::empty().hide_from_accessibility(),
                style.clone(),
            );
            Spacer(Modifier::empty().width(FIELD_GAP));
            let on_pick = Rc::clone(&on_pick);
            ColorField(
                name.clone(),
                Notation::Hex,
                rgb,
                Rc::new(move |rgb| on_pick(color_of(rgb))),
            );
        },
    );
}

// The picked color beside the saved ones.
#[composable(no_skip)]
fn Swatches(picker: Picker) {
    Box(
        Modifier::empty()
            .fill_max_width()
            .height(HAIRLINE)
            .background(liquid_colors().separator),
        BoxSpec::default(),
        || {},
    );
    Row(
        Modifier::empty()
            .fill_max_width()
            .padding_each(0.0, 21.7, 0.0, 0.0),
        RowSpec::default(),
        move || {
            let color = picker.color;
            Box(
                Modifier::empty()
                    .size(Size::new(PREVIEW, PREVIEW))
                    .draw_behind(move |scope| {
                        scope.draw_round_rect(
                            Brush::solid(color),
                            CornerRadii::uniform(PREVIEW_CORNER),
                        );
                    }),
                BoxSpec::default(),
                || {},
            );
            Spacer(Modifier::empty().width(PREVIEW_GAP));
            let picker = picker.clone();
            FlowRow(
                Modifier::empty().weight(1.0),
                FlowSpec::new()
                    .main_axis_spacing(SWATCH_GAP)
                    .cross_axis_spacing(SWATCH_GAP),
                move || {
                    for &swatch in picker.state.swatches.get().iter() {
                        with_key(&levels(swatch), || Swatch(swatch, picker.clone()));
                    }
                    AddSwatch(picker.state, picker.color);
                },
            );
        },
    );
}

// The four levels of a color, by which two swatches are the same.
fn levels(color: Color) -> [u32; 4] {
    [color.r(), color.g(), color.b(), color.a()].map(|share| whole(share, 255))
}

// A saved color: a tap picks it, a long press offers to delete it.
#[composable(no_skip)]
fn Swatch(swatch: Color, picker: Picker) {
    let picked = levels(swatch) == levels(picker.color);
    let name = hex_code(swatch);
    let delete = UiString::Delete.resolve();
    let state = picker.state;
    LiquidContextMenu(
        Modifier::empty(),
        LiquidShape::Circle,
        delete.clone(),
        move |menu| {
            menu.item(
                LiquidMenuItem::new(delete.clone())
                    .icon(icons::TRASH)
                    .destructive(),
                move || state.remove(swatch),
            );
        },
        move || {
            let (name, on_change) = (name.clone(), Rc::clone(&picker.on_change));
            Box(
                Modifier::empty()
                    .size(Size::new(SWATCH, SWATCH))
                    .clickable_with_indication(Indication::NONE, move |_| on_change(swatch))
                    .semantics(move |config| {
                        config.role = Some(SemanticsWidgetRole::Button);
                        config.content_description = Some(name.clone());
                        config.selected = Some(picked);
                    })
                    .draw_behind(move |scope| draw_swatch(scope, swatch, picked)),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

fn draw_swatch(scope: &mut dyn DrawScope, swatch: Color, picked: bool) {
    let center = Point::new(SWATCH * 0.5, SWATCH * 0.5);
    if !picked {
        scope.draw_circle(Brush::solid(swatch), center, SWATCH * 0.5);
        return;
    }
    scope.draw_circle(Brush::solid(swatch), center, SWATCH_CORE);
    scope.draw_circle_stroked(
        Brush::solid(swatch),
        center,
        (SWATCH - SWATCH_RING) * 0.5,
        Stroke::new(SWATCH_RING),
    );
}

#[composable]
fn AddSwatch(state: LiquidColorPickerState, color: Color) {
    let name = UiString::AddSwatch.resolve();
    Box(
        Modifier::empty()
            .size(Size::new(SWATCH, SWATCH))
            .clickable_with_indication(Indication::NONE, move |_| state.add(color))
            .semantics(move |config| {
                config.role = Some(SemanticsWidgetRole::Button);
                config.content_description = Some(name.clone());
            })
            .draw_behind(|scope| {
                scope.draw_circle(
                    Brush::solid(PLUS_DISC),
                    Point::new(SWATCH * 0.5, SWATCH * 0.5),
                    SWATCH * 0.5,
                );
                for (width, height) in [(PLUS_LENGTH, PLUS_WIDTH), (PLUS_WIDTH, PLUS_LENGTH)] {
                    scope.draw_round_rect_at(
                        Rect {
                            x: (SWATCH - width) * 0.5,
                            y: (SWATCH - height) * 0.5,
                            width,
                            height,
                        },
                        Brush::solid(PLUS_SIGN),
                        CornerRadii::uniform(PLUS_WIDTH * 0.5),
                    );
                }
            }),
        BoxSpec::default(),
        || {},
    );
}
