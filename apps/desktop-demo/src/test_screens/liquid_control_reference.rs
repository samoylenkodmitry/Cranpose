use cranpose::{
    composable,
    liquid::prelude::*,
    local_safe_area_insets, rememberMutableStateOf,
    widgets::{Box, BoxSpec, Column, ColumnSpec, Row, RowSpec, Text},
    Alignment, Brush, Color, Modifier, Rect, Size,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Control {
    Slider,
    Toggle,
    Segmented,
    Button,
    ProminentButton,
    Chip,
    FilterChip,
    Card,
    Menu,
    IconButton,
    Search,
    NavBar,
    ListRow,
    Stepper,
    Progress,
    Activity,
    Gauge,
    Disclosure,
    TextField,
    PageIndicator,
    Wheel,
    WheelSame,
    Time,
    Time12,
    PopUp,
    ColorWell,
    Unavailable,
    Group,
    Alert,
    Confirmation,
    Toolbar,
    SwipeActions,
    ContextMenu,
    ScrollEdge,
    Sheet,
    Refresh,
    Date,
    StatusBar,
}

// The names shared with the native app's `REFERENCE_COMPONENT`.
const NAMES: &[(&str, Control)] = &[
    ("slider", Control::Slider),
    ("toggle", Control::Toggle),
    ("segmented", Control::Segmented),
    ("button", Control::Button),
    ("prominent-button", Control::ProminentButton),
    ("chip", Control::Chip),
    ("filter-chip", Control::FilterChip),
    ("card", Control::Card),
    ("menu", Control::Menu),
    ("icon-button", Control::IconButton),
    ("search", Control::Search),
    ("nav-bar", Control::NavBar),
    ("list-row", Control::ListRow),
    ("stepper", Control::Stepper),
    ("progress", Control::Progress),
    ("activity", Control::Activity),
    ("gauge", Control::Gauge),
    ("disclosure", Control::Disclosure),
    ("text-field", Control::TextField),
    ("page-control", Control::PageIndicator),
    ("wheel", Control::Wheel),
    ("wheel-same", Control::WheelSame),
    ("time", Control::Time),
    ("time-12", Control::Time12),
    ("pop-up", Control::PopUp),
    ("color-well", Control::ColorWell),
    ("unavailable", Control::Unavailable),
    ("control-group", Control::Group),
    ("alert", Control::Alert),
    ("confirmation", Control::Confirmation),
    ("toolbar", Control::Toolbar),
    ("swipe-actions", Control::SwipeActions),
    ("context-menu", Control::ContextMenu),
    ("scroll-edge", Control::ScrollEdge),
    ("sheet", Control::Sheet),
    ("refresh", Control::Refresh),
    ("date", Control::Date),
    ("status-bar", Control::StatusBar),
];

impl Control {
    pub(crate) fn parse(name: &str) -> anyhow::Result<Self> {
        NAMES
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, control)| *control)
            .ok_or_else(|| anyhow::anyhow!("unknown reference control: {name}"))
    }
}

#[composable]
pub(crate) fn LiquidControlReference(
    control: Control,
    backdrop: super::liquid_tab_reference::ReferenceBackdrop,
    dark: bool,
    initial: f32,
) {
    let activations = rememberMutableStateOf(|| 0usize);
    LiquidTheme(
        LiquidThemeSpec::system_with_accent(
            if dark {
                SchemeMode::Dark
            } else {
                SchemeMode::Light
            },
            Color::from_rgb_u8(0, if dark { 145 } else { 136 }, 255),
        ),
        move || {
            // The native app's window takes its scheme, and the status bar
            // icons with it.
            cranpose::SystemBarAppearance(if dark {
                cranpose::SystemBarIcons::Light
            } else {
                cranpose::SystemBarIcons::Dark
            });
            let insets = local_safe_area_insets().current();
            Box(
                super::liquid_tab_reference::reference_background(backdrop, dark),
                BoxSpec::default(),
                move || {
                    // The scroll edge and refresh cases keep the label for the
                    // tests and draw no pixels of it over the stripes or the
                    // spinner.
                    let mut caption = liquid_typography().caption1;
                    if matches!(control, Control::ScrollEdge | Control::Refresh) {
                        caption.span_style.color = Some(Color::TRANSPARENT);
                    }
                    Text(
                        "Reference control",
                        Modifier::empty().offset(
                            150.0,
                            if control == Control::NavBar {
                                780.0
                            } else {
                                insets.top + 24.0
                            },
                        ),
                        caption,
                    );
                    Box(
                        Modifier::empty().fill_max_size().offset(
                            0.0,
                            if matches!(
                                control,
                                Control::NavBar
                                    | Control::Toolbar
                                    | Control::ScrollEdge
                                    | Control::Sheet
                                    | Control::Refresh
                            ) {
                                0.0
                            } else {
                                (insets.top - insets.bottom) * 0.5
                            },
                        ),
                        BoxSpec::default().content_alignment(Alignment::CENTER),
                        move || ControlContent(control, initial, activations),
                    );
                    // The toolbar's capsules sit where the count would.
                    if !matches!(
                        control,
                        Control::Toolbar | Control::ScrollEdge | Control::Refresh
                    ) {
                        Text(
                            format!("Activations: {}", activations.get()),
                            Modifier::empty().offset(150.0, 800.0),
                            liquid_typography().caption1,
                        );
                    }
                    if std::env::var("REFERENCE_RECORDING").as_deref() == Ok("1") {
                        super::liquid_tab_reference::RecordingOverlay();
                    }
                },
            );
        },
    );
}

#[composable]
fn ControlContent(control: Control, initial: f32, activations: cranpose::MutableState<usize>) {
    match control {
        Control::Slider | Control::Toggle | Control::Segmented | Control::FilterChip => {
            ReferenceSelection(control, initial, activations);
        }
        Control::Stepper
        | Control::Progress
        | Control::Activity
        | Control::Gauge
        | Control::Disclosure
        | Control::TextField
        | Control::PageIndicator => ReferenceStandard(control, initial),
        Control::Wheel
        | Control::WheelSame
        | Control::Time
        | Control::Time12
        | Control::PopUp
        | Control::ColorWell => ReferencePicker(control, initial),
        Control::Unavailable | Control::Group | Control::Alert => {
            ReferenceContainer(control);
        }
        Control::Confirmation => ReferenceConfirmation(initial as usize),
        Control::Toolbar => ReferenceToolbar(initial as usize),
        Control::SwipeActions => ReferenceSwipeActions(),
        Control::ContextMenu => ReferenceContextMenu(initial as usize),
        Control::ScrollEdge => ReferenceScrollEdge(initial as usize),
        Control::Sheet => ReferenceSheet(initial as usize == 1),
        Control::Refresh => ReferenceRefresh(),
        Control::Date => ReferenceDate(),
        Control::StatusBar => ReferenceStatusBar(),
        _ => ReferenceSurface(control, initial, activations),
    }
}

// The standard controls, in the states the native reference app sets from
// the same `REFERENCE_VALUE`.
#[composable]
fn ReferenceStandard(control: Control, initial: f32) {
    let value = rememberMutableStateOf(move || initial);
    let expanded = rememberMutableStateOf(move || initial == 1.0);
    let page = rememberMutableStateOf(move || initial as usize);
    match control {
        Control::Stepper => LiquidStepper(
            Modifier::empty(),
            value.get(),
            0.0..=1.0,
            0.1,
            move |next| value.set(next),
        ),
        Control::Progress => {
            LiquidLinearProgressIndicator(Modifier::empty().width(300.0), value.get());
        }
        Control::Activity => LiquidActivityIndicator(
            Modifier::empty(),
            spinner_size(initial),
            Some(liquid_colors().accent),
        ),
        Control::Gauge => LiquidGauge(Modifier::empty().width(300.0), value.get(), "Level"),
        Control::Disclosure => LiquidDisclosureGroup(
            Modifier::empty().width(300.0),
            "Details",
            expanded.get(),
            move |next| expanded.set(next),
            || {
                Text(
                    "More information",
                    Modifier::empty().fill_max_width(),
                    centered_body(),
                );
            },
        ),
        Control::TextField => ReferenceTextField(initial == 1.0),
        Control::PageIndicator => {
            Box(
                Modifier::empty().width(300.0),
                BoxSpec::default().content_alignment(Alignment::CENTER),
                move || {
                    LiquidPageControl(Modifier::empty(), 5, page.get(), move |next| page.set(next));
                },
            );
        }
        _ => {}
    }
}

// The fruits the native wheel offers, and the time its time picker shows.
const FRUITS: [&str; 7] = [
    "Apple", "Banana", "Cherry", "Grape", "Lemon", "Mango", "Orange",
];
const SAME: [&str; 7] = ["Grape"; 7];
// The native time picker's frame on this simulator, on either clock.
const TIME_WIDTH: f32 = 320.0;

// The confirmation dialog points at a source where the native app puts one:
// 300 by 44 points in the centre for value 0, a 44 point square near the
// top-left corner for 1 and near the bottom-right corner for 2, 24 points in
// from the sides and 100 from the safe area's edges.
#[composable]
fn ReferenceConfirmation(placement: usize) {
    // The box around the control sits halfway between the insets already.
    let insets = local_safe_area_insets().current();
    let edge = 100.0 + (insets.top + insets.bottom) * 0.5;
    let (alignment, width, horizontal, vertical) = match placement {
        1 => (Alignment::TOP_START, 44.0, 24.0, edge),
        2 => (Alignment::BOTTOM_END, 44.0, 24.0, edge),
        _ => (Alignment::CENTER, 300.0, 0.0, 0.0),
    };
    Box(
        Modifier::empty()
            .fill_max_size()
            .padding_each(horizontal, vertical, horizontal, vertical),
        BoxSpec::default().content_alignment(alignment),
        move || {
            LiquidConfirmationDialog(
                Modifier::empty().width(width).height(44.0),
                true,
                || {},
                "Delete Photo?",
                "This photo will be deleted from all your devices.",
                |scope| {
                    scope.action("Delete", LiquidAlertRole::Destructive, || {});
                    scope.action("Cancel", LiquidAlertRole::Cancel, || {});
                },
                || {},
            );
        },
    );
}

// The containers of other controls, as the native app shows them.
#[composable]
fn ReferenceContainer(control: Control) {
    if control == Control::Alert {
        LiquidAlertDialog(
            || {},
            "Delete Photo?",
            "This photo will be deleted from all your devices.",
            |scope| {
                scope.action("Delete", LiquidAlertRole::Destructive, || {});
                scope.action("Cancel", LiquidAlertRole::Cancel, || {});
            },
        );
        return;
    }
    if control == Control::Group {
        LiquidControlGroup(Modifier::empty().width(300.0), |scope| {
            scope.button("Previous", || {});
            scope.button("Next", || {});
        });
        return;
    }
    LiquidContentUnavailableView(
        Modifier::empty().width(320.0),
        "No Photos",
        "Photos you take appear here.",
        || {
            // SwiftUI's borderless button: the label alone.
            let mut style = liquid_typography().subheadline;
            style.span_style.color = Some(liquid_colors().accent);
            Text("Take Photo", Modifier::empty().clickable(|_| {}), style);
        },
    );
}

// The pickers, at the native app's `REFERENCE_VALUE`.
#[composable]
fn ReferencePicker(control: Control, initial: f32) {
    let selected = rememberMutableStateOf(move || initial as usize);
    match control {
        Control::Time | Control::Time12 => {
            let is_24_hour = matches!(control, Control::Time);
            let state = rememberLiquidTimePickerState(10, 42, Some(is_24_hour));
            LiquidTimePicker(state, Modifier::empty().width(TIME_WIDTH));
        }
        Control::PopUp => LiquidPopUpButton(
            Modifier::empty(),
            "Fruit",
            &FRUITS,
            selected.get(),
            move |next| selected.set(next),
        ),
        Control::ColorWell => LiquidColorWell(
            Modifier::empty(),
            "Color",
            well_color(initial, liquid_colors().is_dark),
            || {},
        ),
        Control::WheelSame => {
            LiquidWheelPicker(Modifier::empty().width(300.0), "Fruit", &SAME, 3, |_| {});
        }
        _ => LiquidWheelPicker(
            Modifier::empty().width(300.0),
            "Fruit",
            &FRUITS,
            selected.get(),
            move |next| selected.set(next),
        ),
    }
}

// SwiftUI's `.blue` for a value of 0 and `.red` for 1, as the native color
// well shows them.
fn well_color(initial: f32, dark: bool) -> Color {
    match (initial > 0.5, dark) {
        (false, false) => Color::from_rgb_u8(0, 136, 255),
        (false, true) => Color::from_rgb_u8(0, 145, 255),
        (true, false) => Color::from_rgb_u8(255, 56, 60),
        (true, true) => Color::from_rgb_u8(255, 66, 69),
    }
}

// A value above 0.5 selects the large spinner, as the native app does.
fn spinner_size(initial: f32) -> LiquidActivityIndicatorSize {
    if initial > 0.5 {
        LiquidActivityIndicatorSize::Large
    } else {
        LiquidActivityIndicatorSize::Medium
    }
}

// A value of 1 fills the field, as the native app does.
#[composable]
fn ReferenceTextField(filled: bool) {
    let text = if filled { "Ada" } else { "" };
    let state = cranpose::remember(|| cranpose_foundation::text::TextFieldState::new(text))
        .with(|state| *state);
    LiquidTextField(Modifier::empty().width(300.0), state, "Name");
}

fn centered_body() -> cranpose::text::TextStyle {
    let mut style = body();
    style.paragraph_style.text_align = cranpose::text::TextAlign::Center;
    style
}

#[composable]
fn ReferenceSelection(control: Control, initial: f32, activations: cranpose::MutableState<usize>) {
    let value = rememberMutableStateOf(move || initial);
    let selected = rememberMutableStateOf(move || initial as usize);
    let checked = rememberMutableStateOf(move || initial == 1.0);
    match control {
        Control::Slider => LiquidSlider(Modifier::empty().width(300.0), value.get(), move |next| {
            value.set(next);
        }),
        Control::Toggle => LiquidToggle(
            Modifier::empty().content_description("Enabled"),
            checked.get(),
            move |next| checked.set(next),
        ),
        Control::Segmented => LiquidSegmentedControl(
            Modifier::empty().width(300.0),
            selected.get(),
            move |next| selected.set(next),
            move |scope| {
                scope.segment("All");
                scope.segment("Unread");
                scope.segment("Saved");
            },
        ),
        Control::FilterChip => LiquidChip(
            Modifier::empty(),
            checked.get(),
            move || {
                checked.set(!checked.get());
                activations.set(activations.get() + 1);
            },
            "Unread".into(),
        ),
        _ => unreachable!("selection controls are dispatched by ControlContent"),
    }
}

#[composable]
fn ReferenceSurface(control: Control, initial: f32, activations: cranpose::MutableState<usize>) {
    match control {
        Control::Button | Control::ProminentButton => {
            let spec = if matches!(control, Control::ProminentButton) {
                GlassButtonSpec::prominent()
            } else {
                GlassButtonSpec::glass()
            };
            ReferenceButton(
                "Continue",
                spec.with_size(GlassButtonSize::Large),
                move || {
                    activations.set(activations.get() + 1);
                },
            );
        }
        Control::Chip => LiquidActionChip(
            Modifier::empty(),
            false,
            move || {
                activations.set(activations.get() + 1);
            },
            "Unread".into(),
        ),
        Control::Card => LiquidCard(Modifier::empty().size_points(300.0, 160.0), || {
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::default().content_alignment(Alignment::CENTER),
                || {
                    Text("Content", Modifier::empty(), body());
                },
            );
        }),
        Control::Menu => ReferenceMenu(initial == 1.0),
        Control::IconButton => GlassIconButton(
            Modifier::empty().content_description("Search"),
            GlassButtonSpec::glass(),
            44.0,
            move || activations.set(activations.get() + 1),
            icons::SEARCH,
        ),
        Control::Search => {
            let state = cranpose::remember(|| cranpose_foundation::text::TextFieldState::new(""))
                .with(|state| *state);
            LiquidSearchField(
                Modifier::empty().width(300.0),
                state,
                LiquidSearchFieldSpec::default(),
            );
        }
        Control::NavBar => ReferenceNavBar(),
        Control::ListRow => ReferenceListRow(initial as usize),
        _ => unreachable!("surface controls are dispatched by ControlContent"),
    }
}

#[composable]
fn ReferenceButton(label: &'static str, spec: GlassButtonSpec, on_click: impl Fn() + 'static) {
    GlassButton(Modifier::empty(), spec.clone(), on_click, move || {
        GlassButtonLabel(label.into(), spec.clone());
    });
}

#[composable]
fn ReferenceNavBar() {
    let scroll = cranpose::remember(|| cranpose::ScrollState::new(0.0)).with(|state| *state);
    let insets = local_safe_area_insets().current();
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default(),
        move || {
            LiquidNavBar(
                Modifier::empty()
                    .fill_max_width()
                    .height(insets.top + liquid_nav_bar_expanded_height()),
                LiquidNavBarSpec::new("Library").with_window_insets(insets),
                scroll,
                || {},
                || {},
            );
        },
    );
}

#[composable]
fn ReferenceMenu(grouped: bool) {
    let expanded = rememberMutableStateOf(|| false);
    LiquidDropdownMenu(
        Modifier::empty(),
        expanded.get(),
        LiquidDropdownMenuSpec::default(),
        move || expanded.set(false),
        move || {
            ReferenceButton("Options", GlassButtonSpec::glass(), move || {
                expanded.set(true);
            });
        },
        move |scope| {
            if grouped {
                scope.header("Document");
            }
            scope.item(LiquidMenuItem::new("Copy"), || {});
            scope.item(LiquidMenuItem::new("Share"), || {});
            if grouped {
                scope.separator();
                scope.header("Danger");
            }
            scope.item(LiquidMenuItem::new("Delete").destructive(), || {});
            if grouped {
                scope.item(LiquidMenuItem::new("Cancel"), || {});
            }
        },
    );
}

#[cfg(test)]
#[path = "tests/liquid_control_reference_tests.rs"]
mod tests;

// The native toolbar variants: 0 a lone item and a pair at the far end, 1 a
// lone item and a prominent one, 2 a pair of icons and a lone one, 3 three
// icons, then a text item beside an icon.
#[composable]
fn ReferenceToolbar(variant: usize) {
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default().content_alignment(Alignment::BOTTOM_START),
        move || {
            LiquidToolbar(Modifier::empty(), move |toolbar| match variant {
                1 => {
                    toolbar.button("Edit", || {});
                    toolbar.flexible_space();
                    toolbar.prominent_button("Done", || {});
                }
                2 => {
                    toolbar.icon_button(icons::SHARE, "Share", || {});
                    toolbar.icon_button(icons::TRASH, "Delete", || {});
                    toolbar.flexible_space();
                    toolbar.icon_button(icons::PLUS, "Add", || {});
                }
                3 => {
                    toolbar.icon_button(icons::SHARE, "Share", || {});
                    toolbar.icon_button(icons::TRASH, "Delete", || {});
                    toolbar.icon_button(icons::FOLDER, "Move", || {});
                    toolbar.flexible_space();
                    toolbar.button("Edit", || {});
                    toolbar.icon_button(icons::PLUS, "Add", || {});
                }
                _ => {
                    toolbar.button("Edit", || {});
                    toolbar.flexible_space();
                    toolbar.button("Share", || {});
                    toolbar.button("Delete", || {});
                }
            });
        },
    );
}

// The native fixture's stripes and solids under the top edge, 100 points
// wide each: black, stripes that alternate black and white every 3 points,
// stripes that alternate every 12, and white to the right edge. Variant 0
// starts them below the status bar, as the native list at rest; the others
// run them under it, as the native list scrolled. Variant 2 frosts the edge
// with the hard style, 3, 4, 6 and 7 with the bars' own frost to the bottom of
// the bar that stands over it in the native variant, and the others soften
// it. Variants 11 to 13 frost the bottom edge too, from the top of a bar.
#[composable]
fn ReferenceScrollEdge(variant: usize) {
    let insets = local_safe_area_insets().current();
    let (bar, style) = scroll_edge_bar(variant);
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default(),
        move || {
            Row(
                Modifier::empty().fill_max_size().padding_each(
                    0.0,
                    if variant == 0 { insets.top } else { 0.0 },
                    0.0,
                    0.0,
                ),
                RowSpec::default(),
                || {
                    for column in 0..4 {
                        let width = if column == 3 {
                            Modifier::empty().weight(1.0)
                        } else {
                            Modifier::empty().width(100.0)
                        };
                        Box(
                            width
                                .fill_max_height()
                                .draw_behind(move |scope| stripes(scope, column)),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                },
            );
            LiquidScrollEdgeEffect(
                Modifier::empty().fill_max_width().height(insets.top + bar),
                LiquidScrollEdge::Top,
                style,
            );
            if variant == 6 || variant == 7 {
                Box(
                    Modifier::empty()
                        .offset(0.0, insets.top)
                        .fill_max_width()
                        .height(bar),
                    BoxSpec::default().content_alignment(Alignment::CENTER),
                    || {
                        Text("Bar", Modifier::empty(), liquid_typography().body);
                    },
                );
            }
            if (11..=13).contains(&variant) {
                ReferenceBottomBar();
            }
            if matches!(variant, 5 | 8 | 9) {
                Box(
                    Modifier::empty().fill_max_size(),
                    BoxSpec::default().content_alignment(Alignment::BOTTOM_START),
                    || {
                        LiquidToolbar(Modifier::empty(), |toolbar| {
                            toolbar.button("Edit", || {});
                            toolbar.flexible_space();
                            toolbar.button("Share", || {});
                        });
                    },
                );
            }
        },
    );
}

// A bar 44 points tall over the home indicator, with its frost.
#[composable]
fn ReferenceBottomBar() {
    let bottom = local_safe_area_insets().current().bottom;
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default().content_alignment(Alignment::BOTTOM_START),
        move || {
            LiquidScrollEdgeEffect(
                Modifier::empty().fill_max_width().height(bottom + 44.0),
                LiquidScrollEdge::Bottom,
                LiquidScrollEdgeEffectStyle::Bar,
            );
            Box(
                Modifier::empty()
                    .padding_each(0.0, 0.0, 0.0, bottom)
                    .fill_max_width()
                    .height(44.0),
                BoxSpec::default().content_alignment(Alignment::CENTER),
                || {
                    Text("Bar", Modifier::empty(), body());
                },
            );
        },
    );
}

// The body style in the label colour, which the body style leaves unset.
fn body() -> cranpose::text::TextStyle {
    let mut style = liquid_typography().body;
    style.span_style.color = Some(liquid_colors().label);
    style
}

// The native fixture's sheet of a centred label: at its medium detent, or at
// its large one when `large`.
#[composable]
fn ReferenceSheet(large: bool) {
    let state = rememberLiquidSheetState(large);
    LiquidModalBottomSheet(
        state,
        || {},
        || {
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::default().content_alignment(Alignment::CENTER),
                || {
                    Text("Sheet content", Modifier::empty(), body());
                },
            );
        },
    );
}

// The native fixture's list of 20 rows, refreshing from the start, below
// the status bar as UIKit insets a table.
#[composable]
fn ReferenceRefresh() {
    let scroll = cranpose::rememberScrollState!(0.0);
    let top = local_safe_area_insets().current().top;
    LiquidPullToRefreshBox(
        Modifier::empty()
            .fill_max_size()
            .padding_each(0.0, top, 0.0, 0.0),
        true,
        "Refresh",
        || {},
        move || {
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .vertical_scroll(scroll, false),
                ColumnSpec::default(),
                || {
                    for row in 1..=20 {
                        LiquidListRow(
                            Modifier::empty().fill_max_width(),
                            LiquidListRowSpec::default().with_separator(true),
                            || {},
                            move || {
                                Text(format!("Row {row}"), Modifier::empty(), body());
                            },
                        );
                    }
                },
            );
        },
    );
}

// Three list rows as the native tables show them: 300 points wide in an even
// variant and as wide as the screen in an odd one, plain in 0 and 1 and in a
// section on the grouped background in 2 and 3. Variant 4 shows one plain row
// of each width, for the margins that go with it.
#[composable]
fn ReferenceListRow(variant: usize) {
    if variant == 4 {
        Column(Modifier::empty(), ColumnSpec::default(), || {
            for width in [
                320.0, 340.0, 350.0, 360.0, 370.0, 375.0, 380.0, 385.0, 390.0, 395.0, 402.0,
            ] {
                Box(
                    Modifier::empty().size_points(width, 54.0),
                    BoxSpec::default(),
                    || ReferenceContentRow(true),
                );
            }
        });
        return;
    }
    let grouped = variant >= 2;
    let wide = !variant.is_multiple_of(2);
    let table = if wide {
        Modifier::empty().fill_max_width()
    } else {
        Modifier::empty().width(300.0)
    };
    let table = table.height(240.0);
    if !grouped {
        Column(table, ColumnSpec::default(), || {
            for _ in 0..3 {
                ReferenceContentRow(true);
            }
        });
        return;
    }
    let background = if liquid_colors().is_dark {
        Color::BLACK
    } else {
        Color::from_rgb_u8(242, 242, 247)
    };
    let inset = if wide { 16.0 } else { 0.0 };
    Box(
        table.draw_behind(move |scope| scope.draw_rect(Brush::solid(background))),
        BoxSpec::default(),
        move || {
            LiquidListSection(
                Modifier::empty().padding_each(inset, 35.0, inset, 0.0),
                "",
                || {
                    for row in 0..3 {
                        ReferenceContentRow(row < 2);
                    }
                },
            );
        },
    );
}

#[composable]
fn ReferenceContentRow(separator: bool) {
    LiquidListRow(
        Modifier::empty(),
        LiquidListRowSpec::default().with_separator(separator),
        || {},
        || {
            Text("Content", Modifier::empty(), body());
        },
    );
}

// The native fixture's graphical date picker on 15 January 2026, a month
// away from the simulator's today.
#[composable]
fn ReferenceDate() {
    let state = rememberLiquidDatePickerState(
        CalendarDate::new(2026, 1, 15),
        CalendarDate::new(2026, 11, 18).expect("a date"),
    );
    LiquidDatePicker(
        state,
        CalendarDate::new(2026, 11, 18).expect("a date"),
        Modifier::empty().width(320.0),
    );
}

// The height of the bar over the top edge in scroll edge variant `variant`
// and the style of the effect under it.
fn scroll_edge_bar(variant: usize) -> (f32, LiquidScrollEdgeEffectStyle) {
    match variant {
        2 => (0.0, LiquidScrollEdgeEffectStyle::Hard),
        3 | 4 => (54.0, LiquidScrollEdgeEffectStyle::Bar),
        6 => (44.0, LiquidScrollEdgeEffectStyle::Bar),
        7 => (100.0, LiquidScrollEdgeEffectStyle::Bar),
        _ => (0.0, LiquidScrollEdgeEffectStyle::Soft),
    }
}

// Column `column` of the scroll edge fixture: black, stripes with a period of
// 6 points, stripes with a period of 24, or white.
fn stripes(scope: &mut dyn cranpose::DrawScope, column: usize) {
    let size = scope.size();
    let period: f32 = match column {
        0 => {
            scope.draw_rect(Brush::solid(Color::BLACK));
            return;
        }
        1 => 6.0,
        2 => 24.0,
        _ => {
            scope.draw_rect(Brush::solid(Color::WHITE));
            return;
        }
    };
    scope.draw_rect(Brush::solid(Color::WHITE));
    let mut x = 0.0;
    while x < size.width {
        scope.draw_rect_at(
            Rect {
                x,
                y: 0.0,
                width: (period * 0.5).min(size.width - x),
                height: size.height,
            },
            Brush::solid(Color::BLACK),
        );
        x += period;
    }
}

// A list row with Flag and a destructive Delete at its trailing edge and Pin
// at its leading edge, as the native fixture shows them.
#[composable]
fn ReferenceSwipeActions() {
    let colors = liquid_colors();
    LiquidSwipeActions(
        Modifier::empty().width(300.0).height(44.0),
        move |scope| {
            scope.trailing("Delete", colors.destructive, || {});
            scope.trailing("Flag", colors.warning, || {});
            scope.leading("Pin", colors.accent, || {});
        },
        || {
            LiquidListRow(
                Modifier::empty().width(300.0),
                LiquidListRowSpec::default().with_separator(true),
                || {},
                || {
                    Text("Content", Modifier::empty(), body());
                },
            );
        },
    );
}

// A 160 by 100 tile with Copy, Share and a destructive Delete in its context
// menu, as the native fixture shows it. Variant 0 sits in the middle of the
// screen, 1 near its bottom edge, 2 against its left edge and 4 71 points
// left of the middle; 3 lifts a 240 by 160 preview in place of the tile.
#[composable]
fn ReferenceContextMenu(variant: usize) {
    let (x, y) = match variant {
        1 => (0.0, 330.0),
        2 => (-110.0, 0.0),
        4 => (-71.0, 0.0),
        _ => (0.0, 0.0),
    };
    let modifier = Modifier::empty().offset(x, y).size(Size::new(160.0, 100.0));
    let actions = |scope: &LiquidMenuScope| {
        scope.item(LiquidMenuItem::new("Copy"), || {});
        scope.item(LiquidMenuItem::new("Share"), || {});
        scope.item(LiquidMenuItem::new("Delete").destructive(), || {});
    };
    let photo = || {
        ReferenceTile(
            "Photo",
            Size::new(160.0, 100.0),
            liquid_colors().accent,
            16.0,
        );
    };
    if variant == 3 {
        LiquidContextMenuWithPreview(
            modifier,
            "Photo options",
            actions,
            || {
                ReferenceTile(
                    "Preview",
                    Size::new(240.0, 160.0),
                    liquid_colors().warning,
                    0.0,
                );
            },
            photo,
        );
    } else {
        LiquidContextMenu(
            modifier,
            LiquidShape::RoundedRect(16.0),
            "Photo options",
            actions,
            photo,
        );
    }
}

// A `size` tile filled with `fill`, its corners rounded by `radius`, with
// `label` in white in its middle.
#[composable]
fn ReferenceTile(label: &'static str, size: Size, fill: Color, radius: f32) {
    Box(
        Modifier::empty()
            .size(size)
            .background(fill)
            .rounded_corners(radius),
        BoxSpec::default().content_alignment(Alignment::CENTER),
        move || {
            let mut style = liquid_typography().body;
            style.span_style.color = Some(Color::WHITE);
            Text(label, Modifier::empty(), style);
        },
    );
}

#[composable]
fn ReferenceStatusBar() {
    let icons = rememberMutableStateOf(|| cranpose::SystemBarIcons::Light);
    cranpose::SystemBarAppearance(icons.get());
    Column(
        Modifier::empty(),
        ColumnSpec::default().vertical_arrangement(cranpose::LinearArrangement::SpacedBy(16.0)),
        move || {
            ReferenceButton(
                "Light icons",
                GlassButtonSpec::glass().with_size(GlassButtonSize::Large),
                move || {
                    icons.set(cranpose::SystemBarIcons::Light);
                },
            );
            ReferenceButton(
                "Dark icons",
                GlassButtonSpec::glass().with_size(GlassButtonSize::Large),
                move || {
                    icons.set(cranpose::SystemBarIcons::Dark);
                },
            );
            ReferenceButton(
                "Worker light",
                GlassButtonSpec::glass().with_size(GlassButtonSize::Large),
                || {
                    let apply = || {
                        if let Some(host) = cranpose::host_controller() {
                            host.set_system_bar_icons(cranpose::SystemBarIcons::Light);
                        }
                    };
                    #[cfg(not(any(
                        target_os = "zkvm",
                        all(target_os = "hermit", target_vendor = "cranos")
                    )))]
                    drop(std::thread::spawn(apply));
                    #[cfg(any(
                        target_os = "zkvm",
                        all(target_os = "hermit", target_vendor = "cranos")
                    ))]
                    apply();
                },
            );
        },
    );
}
