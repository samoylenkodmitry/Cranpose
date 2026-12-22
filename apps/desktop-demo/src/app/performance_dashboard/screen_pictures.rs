// The windows a run compared, under a framework card's bars: each subject's
// with the tiles marked that differ, and the reference's.

use std::rc::Rc;

use cranpose::{AsyncImage, ImageRequest};
use cranpose_core::MutableState;
use cranpose_ui::{
    composable,
    text::FontWeight,
    widgets::{BoxWithConstraints, BoxWithConstraintsScope, FlowRow, FlowSpec},
    Color, Column, ColumnSpec, ContentScale, LinearArrangement, Modifier, Size, Text, TextOptions,
    TextOverflow, TextWithOptions,
};

use super::{runs::PerfPictures, text_style, Palette, PerfRun, DATA_URL};

const GAP: f32 = 12.0;
// The least width of a window in the grid, and of one of a pair side by side.
const CELL_WIDTH: f32 = 200.0;
const MOST_CELLS: usize = 12;
const PAIR_WIDTH: f32 = 420.0;
// Every window of a Linux run is 1280 x 820.
const HEIGHT_OF_WIDTH: f32 = 820.0 / 1280.0;

// One window: where its picture is, whose it is and what the comparison says.
#[derive(Clone, Debug, PartialEq)]
struct Window {
    name: String,
    label: String,
    verdict: String,
    differs: bool,
}

// The pictures of `scenario`'s windows, the reference's first, then from the
// closest to it to the furthest, and why a subject has none. A click on one
// shows it large beside the reference.
#[composable]
pub(super) fn ScreenPictures(palette: Palette, run: Rc<PerfRun>, scenario: String) {
    let opened = cranpose_core::rememberMutableStateOf(|| None::<String>);
    let Some(pictures) = run.compared_pictures(&scenario) else {
        return;
    };
    let folder = match &pictures.folder {
        Some(folder) => format!("{DATA_URL}/{folder}"),
        None => return,
    };
    let windows = windows_of(&run, pictures);
    let missing = missing_lines(&run, pictures);
    let (reference, frame) = (pictures.reference.clone(), pictures.frame);
    Column(
        Modifier::empty().fill_max_width(),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(8.0)),
        move || {
            Text(
                format!("Pictures against {reference}'s"),
                Modifier::empty(),
                text_style(14.0, palette.text, Some(FontWeight::BOLD)),
            );
            Text(
                format!(
                    "Each window stopped on frame {frame}. The red tiles are not where {reference} \
                     draws them, or look different there. Click a window to see both."
                ),
                Modifier::empty(),
                text_style(12.0, palette.muted, None),
            );
            let (windows, folder) = (windows.clone(), folder.clone());
            BoxWithConstraints(Modifier::empty().fill_max_width(), move |scope| {
                let width = scope.constraints().max_width;
                WindowGrid(palette, windows.clone(), folder.clone(), opened, width);
            });
            for line in &missing {
                Text(
                    line.clone(),
                    Modifier::empty(),
                    text_style(12.0, palette.open, None),
                );
            }
        },
    );
}

fn windows_of(run: &PerfRun, pictures: &PerfPictures) -> Vec<Window> {
    let mut compared: Vec<(&String, f64)> = pictures
        .changed_pct
        .iter()
        .map(|(name, changed)| (name, *changed))
        .collect();
    compared.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(b.0)));
    let reference = Window {
        name: "reference".to_string(),
        label: pictures.reference.clone(),
        verdict: "the expected picture".to_string(),
        differs: false,
    };
    let subjects = compared.into_iter().map(|(name, changed)| Window {
        name: name.clone(),
        label: run.label_of(name).to_string(),
        verdict: if changed == 0.0 {
            "no tile differs".to_string()
        } else {
            format!("{changed:.1}% of the tiles differ")
        },
        differs: changed > pictures.limit_pct,
    });
    std::iter::once(reference).chain(subjects).collect()
}

fn missing_lines(run: &PerfRun, pictures: &PerfPictures) -> Vec<String> {
    pictures
        .missing
        .iter()
        .map(|(name, reason)| format!("No picture of {}: {reason}.", run.label_of(name)))
        .collect()
}

// How many boxes at least `least` wide fit in `width` side by side, up to
// `most`, and the width of each.
fn columns(width: f32, least: f32, most: usize) -> (usize, f32) {
    let width_of = |count: usize| (width - GAP * (count - 1) as f32) / count as f32;
    let count = (1..=most)
        .rev()
        .find(|&count| width_of(count) >= least)
        .unwrap_or(1);
    (count, width_of(count).floor())
}

#[composable]
fn WindowGrid(
    palette: Palette,
    windows: Vec<Window>,
    folder: String,
    opened: MutableState<Option<String>>,
    width: f32,
) {
    let spacing = FlowSpec::default()
        .main_axis_spacing(GAP)
        .cross_axis_spacing(GAP);
    Column(
        Modifier::empty().fill_max_width(),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(GAP)),
        move || {
            let open = opened.get();
            let shown = windows
                .iter()
                .skip(1)
                .find(|window| open.as_ref() == Some(&window.name));
            if let Some(window) = shown {
                let pair = [window.clone(), windows[0].clone()];
                let (_, side) = columns(width, PAIR_WIDTH, 2);
                let folder = folder.clone();
                FlowRow(Modifier::empty().fill_max_width(), spacing, move || {
                    for window in &pair {
                        WindowPicture(palette, window.clone(), folder.clone(), side, None);
                    }
                });
            }
            let (_, side) = columns(width, CELL_WIDTH, MOST_CELLS);
            let (windows, folder) = (windows.clone(), folder.clone());
            FlowRow(Modifier::empty().fill_max_width(), spacing, move || {
                for window in &windows {
                    WindowPicture(palette, window.clone(), folder.clone(), side, Some(opened));
                }
            });
        },
    );
}

// A window's picture `width` wide over its name and the comparison's verdict.
// With `opened`, a click opens it there, or closes it.
#[composable]
fn WindowPicture(
    palette: Palette,
    window: Window,
    folder: String,
    width: f32,
    opened: Option<MutableState<Option<String>>>,
) {
    let modifier = Modifier::empty().width(width);
    let modifier = match opened {
        Some(opened) => {
            let name = window.name.clone();
            modifier.clickable(move |_| {
                opened.update(|open| {
                    *open = (open.as_ref() != Some(&name)).then(|| name.clone());
                });
            })
        }
        None => modifier,
    };
    Column(
        modifier,
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(2.0)),
        move || {
            AsyncImage(
                ImageRequest::new(format!("{folder}/{}.webp", window.name)),
                Some(format!("The window of {}", window.label)),
                Modifier::empty()
                    .size(Size::new(width, (width * HEIGHT_OF_WIDTH).round()))
                    .background(palette.background),
                ContentScale::Fit,
                || {},
                move |failure| {
                    render_line(failure.to_string(), 10.0, palette.open);
                },
            );
            render_line(window.label.clone(), 12.0, palette.text);
            let color = if window.differs {
                palette.open
            } else {
                palette.muted
            };
            render_line(window.verdict.clone(), 11.0, color);
        },
    );
}

fn render_line(text: String, size: f32, color: Color) {
    TextWithOptions(
        text,
        Modifier::empty(),
        text_style(size, color, None),
        TextOptions {
            overflow: TextOverflow::Ellipsis,
            max_lines: Some(1),
            ..TextOptions::default()
        },
    );
}
