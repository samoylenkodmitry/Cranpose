use cranpose_core::location_key;
use cranpose_foundation::lazy::{LazyListScope, rememberLazyListState};
use cranpose_ui::{
    Box, BoxSpec, Color, LayoutBox, LazyColumn, LazyColumnSpec, Modifier, SwipeToDismiss,
    SwipeToDismissSpec, Text, TextStyle, composable,
    text::{SpanStyle, TextUnit},
};

use crate::support;

const FRAME_WIDTH: u32 = 320;
const FRAME_HEIGHT: u32 = 480;

fn bright_text_pixels(pixels: &[u8]) -> usize {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[0] > 120 && pixel[1] > 90 && pixel[2] > 40)
        .count()
}

fn layout_texts(root: &LayoutBox) -> Vec<String> {
    fn walk(node: &LayoutBox, out: &mut Vec<String>) {
        if let Some(text) = node.node_data.modifier_slices().text_content() {
            out.push(text.to_string());
        }
        for child in &node.children {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

#[composable]
fn SwipeRows() {
    let style = TextStyle::from_span_style(SpanStyle {
        color: Some(Color(1.0, 0.85, 0.4, 1.0)),
        font_size: TextUnit::Sp(16.0),
        ..Default::default()
    });
    let list_state = rememberLazyListState();
    LazyColumn(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(Color(0.02, 0.03, 0.05, 1.0)),
        list_state,
        LazyColumnSpec::default(),
        move |scope| {
            scope.items(5, move |index| {
                let style = style.clone();
                SwipeToDismiss(
                    Modifier::empty().fill_max_width().height(56.0),
                    SwipeToDismissSpec::default(),
                    || {},
                    move || {
                        Text(
                            format!("Row {index}"),
                            Modifier::empty().padding(16.0),
                            style.clone(),
                        );
                    },
                );
            });
        },
    );
}

#[test]
fn swipe_to_dismiss_rows_render_inside_lazy_column() {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping (headless WGPU init failed): {err}");
            return;
        }
    };

    let root_key = location_key(file!(), line!(), column!());
    let mut shell = cranpose_app_shell::AppShell::new(renderer, root_key, SwipeRows);
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    shell.update();

    let texts = shell
        .layout_tree()
        .map_or_default(|tree| layout_texts(tree.root()));
    assert!(
        texts.iter().any(|text| text == "Row 0"),
        "SwipeToDismiss content must compose inside a LazyColumn item, got {texts:?}"
    );

    let frame = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("frame capture");
    let bright = bright_text_pixels(&frame.pixels);
    assert!(
        bright > 200,
        "SwipeToDismiss rows must rasterize glyphs inside a LazyColumn, bright pixels={bright}"
    );
}

const ROW_HEIGHT: f32 = 60.0;
const ROW_MIDDLE: usize = 30;

// A row without a ground of its own over a red action.
#[composable]
fn ClearRow() {
    SwipeToDismiss(
        Modifier::empty().fill_max_width(),
        SwipeToDismissSpec::default()
            .with_max_offset_fraction(0.5)
            .with_confirm_dismiss(|_| false)
            .with_background(|_| {
                Box(
                    Modifier::empty()
                        .fill_max_width()
                        .height(ROW_HEIGHT)
                        .background(Color(1.0, 0.0, 0.0, 1.0)),
                    BoxSpec::new(),
                    || {},
                );
            }),
        || {},
        || {
            Box(
                Modifier::empty().fill_max_width().height(ROW_HEIGHT),
                BoxSpec::new(),
                || {},
            );
        },
    );
}

// The columns of the row that show the action.
fn action_columns(pixels: &[u8]) -> Vec<usize> {
    let start = ROW_MIDDLE * FRAME_WIDTH as usize * 4;
    pixels[start..start + FRAME_WIDTH as usize * 4]
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(_, pixel)| pixel[0] > 200)
        .map(|(column, _)| column)
        .collect()
}

#[test]
fn a_clear_row_shows_its_action_only_where_it_left() {
    let Ok((_lock, renderer)) = support::headless_renderer_parts() else {
        eprintln!("skipping: no headless WGPU");
        return;
    };
    let root_key = location_key(file!(), line!(), column!());
    let mut shell = cranpose_app_shell::AppShell::new(renderer, root_key, ClearRow);
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    shell.update();
    let shown = |shell: &mut cranpose_app_shell::AppShell<cranpose_render_wgpu::WgpuRenderer>| {
        let frame = shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("frame capture");
        action_columns(&frame.pixels)
    };
    assert!(shown(&mut shell).is_empty(), "no action shows at rest");

    let middle = ROW_HEIGHT / 2.0;
    shell.set_cursor(40.0, middle);
    shell.pointer_pressed();
    for x in [60.0, 90.0, 120.0] {
        shell.set_cursor(x, middle);
        shell.update();
    }
    let columns = shown(&mut shell);
    assert_eq!(columns.first(), Some(&0));
    assert!(
        columns
            .last()
            .is_some_and(|&last| (60..=90).contains(&last)),
        "the action shows only left of the row, which moved 80 px, got {columns:?}"
    );

    // The finger lets go and lands on the row again while it moves back. That tap must not hold it.
    shell.pointer_released();
    shell.update();
    shell.set_cursor(50.0, middle);
    shell.pointer_pressed();
    shell.update();
    shell.pointer_released();
    for _ in 0..120 {
        shell.update_after_frame_interval(std::time::Duration::from_millis(16));
    }
    assert!(
        shown(&mut shell).is_empty(),
        "the row returned and covers its action"
    );
}
