use cranpose_core::{remember, rememberMutableStateOf, CollectEvents, MutableState};
use cranpose_foundation::{
    text::TextFieldState, LiveRegionMode, ProgressBarRangeInfo, SemanticsSetProgress,
    SemanticsWidgetRole,
};
use cranpose_services::{isSystemInDarkTheme, rememberClipboardPastes};
use cranpose_ui::{
    composable,
    widgets::{FlowRow, FlowSpec},
    BasicTextField, Button, ButtonSpec, Color, Column, ColumnSpec, LinearArrangement, Modifier,
    Row, RowSpec, Text, TextStyle,
};

#[composable]
pub fn AccessibilityRobotScreen() {
    let count = rememberMutableStateOf(|| 0i32);
    let volume = rememberMutableStateOf(|| 30.0f32);
    let notes = remember(|| TextFieldState::new("initial")).with(|state| *state);
    let password = remember(|| TextFieldState::new("robot-secret-value")).with(|state| *state);
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(Color::WHITE)
            .padding(12.0)
            // Android's UI Automator finds a tag as the view id resource name.
            .semantics(|config| config.test_tags_as_resource_id = Some(true)),
        ColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(8.0)),
        move || {
            Row(
                Modifier::empty(),
                RowSpec::new().horizontal_arrangement(LinearArrangement::SpacedBy(12.0)),
                || {
                    Text("Accessibility robot", Modifier::empty(), robot_text_style());
                    Text(
                        if isSystemInDarkTheme() {
                            "Dark theme"
                        } else {
                            "Light theme"
                        },
                        Modifier::empty(),
                        robot_text_style(),
                    );
                },
            );
            // Two groups side by side in a desktop window, one above the other
            // on a phone: a reader only reaches what the window shows.
            FlowRow(
                Modifier::empty().fill_max_width(),
                FlowSpec::new()
                    .main_axis_spacing(16.0)
                    .cross_axis_spacing(8.0),
                move || {
                    Column(Modifier::empty(), robot_group(), move || {
                        RobotActionControls(count);
                    });
                    Column(Modifier::empty(), robot_group(), move || {
                        RobotValueControls(volume, notes, password);
                    });
                },
            );
        },
    );
}

fn robot_group() -> ColumnSpec {
    ColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(8.0))
}

#[composable]
fn RobotActionControls(count: MutableState<i32>) {
    RobotNavigationControls();
    RobotOverlappingControls();
    Row(
        Modifier::empty().merge_descendants(),
        RowSpec::default(),
        move || {
            Text("Account", Modifier::empty(), robot_text_style());
            Text("Account", Modifier::empty(), robot_text_style());
            RobotButton("Remove", true, Modifier::empty(), move || {
                count.set(count.get() + 1);
            });
        },
    );
    Row(Modifier::empty(), RowSpec::default(), move || {
        // UI test tools find this button by its tag.
        RobotButton(
            "Increase",
            true,
            Modifier::empty().test_tag("increase-button"),
            move || count.set(count.get() + 1),
        );
        RobotButton("Decrease", true, Modifier::empty(), move || {
            count.set(count.get() - 1);
        });
        RobotButton("Disabled action", false, Modifier::empty(), move || {
            count.set(count.get() + 100);
        });
    });
    Text(
        format!("Action count: {}", count.get()),
        Modifier::empty().semantics(|config| config.live_region = Some(LiveRegionMode::Polite)),
        robot_text_style(),
    );
}

#[composable]
fn RobotValueControls(volume: MutableState<f32>, notes: TextFieldState, password: TextFieldState) {
    BasicTextField(notes, field_modifier("Notes"), robot_text_style());
    Text(
        format!("Edited: {}", notes.text()),
        Modifier::empty(),
        robot_text_style(),
    );
    BasicTextField(
        password,
        field_modifier("Passphrase").password(),
        robot_text_style(),
    );
    Text(
        "Loading",
        Modifier::empty().height(48.0).semantics(|config| {
            config.role = Some(SemanticsWidgetRole::ProgressBar);
            config.progress = Some(ProgressBarRangeInfo::new(40.0, 0.0, 100.0, 0));
        }),
        robot_text_style(),
    );
    Text(
        "Volume",
        Modifier::empty().height(48.0).semantics(move |config| {
            config.progress = Some(ProgressBarRangeInfo::new(volume.get(), 0.0, 100.0, 0));
            config.set_progress = Some(SemanticsSetProgress::new(move |value| {
                volume.set(value);
                true
            }));
        }),
        robot_text_style(),
    );
    Text(
        format!("Volume value: {}", volume.get()),
        Modifier::empty(),
        robot_text_style(),
    );
    Text(
        "Decorative secret",
        Modifier::empty().hide_from_accessibility(),
        robot_text_style(),
    );
    RobotPastedFile();
}

#[composable]
fn RobotPastedFile() {
    let pasted = rememberMutableStateOf(|| None::<String>);
    CollectEvents(rememberClipboardPastes(), (), move |data| {
        let file = data.items.first();
        pasted.set(file.map(|file| file.display_name()));
    });
    if let Some(name) = pasted.get() {
        Text(
            format!("Pasted: {name}"),
            Modifier::empty(),
            robot_text_style(),
        );
    }
}

#[composable]
fn RobotDialog(
    title: &'static str,
    close_label: &'static str,
    visible: MutableState<bool>,
    content: impl Fn() + 'static,
) {
    let content = std::rc::Rc::new(content);
    let notes = remember(|| TextFieldState::new("")).with(|state| *state);
    cranpose_ui::widgets::dialog::Dialog(
        cranpose_ui::widgets::dialog::DialogSpec::default(),
        move |_| visible.set(false),
        move || {
            let content = std::rc::Rc::clone(&content);
            Column(
                Modifier::empty()
                    .width(280.0)
                    .background(Color::WHITE)
                    .padding(16.0),
                ColumnSpec::default(),
                move || {
                    Text(title, Modifier::empty(), robot_text_style());
                    content();
                    BasicTextField(notes, field_modifier("Dialog notes"), robot_text_style());
                    RobotButton(close_label, true, Modifier::empty(), move || {
                        visible.set(false);
                    });
                },
            );
        },
    );
}

#[composable]
fn RobotOverlappingControls() {
    let count = rememberMutableStateOf(|| 0i32);
    Row(Modifier::empty(), RowSpec::default(), move || {
        cranpose_ui::Box(
            Modifier::empty().size(cranpose_ui::Size::new(160.0, 48.0)),
            cranpose_ui::BoxSpec::default(),
            move || {
                for (label, increment) in [("Rear action", 1), ("Front action", 10)] {
                    Text(
                        label,
                        Modifier::empty()
                            .size(cranpose_ui::Size::new(160.0, 48.0))
                            .clickable(move |_| count.set(count.get() + increment)),
                        robot_text_style(),
                    );
                }
            },
        );
        Text(
            format!("Overlap count: {}", count.get()),
            Modifier::empty(),
            robot_text_style(),
        );
    });
}

fn robot_text_style() -> TextStyle {
    let mut style = TextStyle::default();
    style.span_style.color = Some(Color::BLACK);
    style
}

fn field_modifier(name: &str) -> Modifier {
    Modifier::empty()
        .width(280.0)
        .height(48.0)
        .content_description(name)
}

#[composable]
fn RobotButton(
    label: &'static str,
    enabled: bool,
    modifier: Modifier,
    action: impl FnMut() + 'static,
) {
    Button(
        modifier
            .height(48.0)
            .padding_horizontal(8.0)
            .semantics(move |config| {
                config.enabled = enabled;
            }),
        ButtonSpec::default(),
        action,
        move || {
            Text(label, Modifier::empty(), robot_text_style());
        },
    );
}

#[composable]
fn RobotNavigationControls() {
    let delivery = rememberMutableStateOf(|| 1usize);
    let preferences = rememberMutableStateOf(|| false);
    let confirmation = rememberMutableStateOf(|| false);
    Row(
        Modifier::empty().selectable_group(),
        RowSpec::default(),
        move || {
            for (index, label) in ["Standard", "Express", "Collection"]
                .into_iter()
                .enumerate()
            {
                Text(
                    label,
                    Modifier::empty()
                        .size(cranpose_ui::Size::new(100.0, 48.0))
                        .selectable(
                            delivery.get() == index,
                            Some(SemanticsWidgetRole::RadioButton),
                            move || delivery.set(index),
                        ),
                    robot_text_style(),
                );
            }
        },
    );
    RobotButton("Open preferences", true, Modifier::empty(), move || {
        preferences.set(true);
    });
    if preferences.get() {
        RobotDialog("Preferences", "Close preferences", preferences, move || {
            RobotButton("Open confirmation", true, Modifier::empty(), move || {
                confirmation.set(true);
            });
            if confirmation.get() {
                RobotDialog("Confirmation", "Close confirmation", confirmation, || {});
            }
        });
    }
}
