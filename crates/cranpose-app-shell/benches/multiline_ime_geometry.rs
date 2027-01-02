#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements and steady-ledger phase markers"
)]

use std::{cell::Cell, hint::black_box, rc::Rc, time::Instant};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, remember, rememberMutableStateOf};
use cranpose_foundation::text::{TextFieldBuffer, TextFieldLineLimits, TextFieldState};
use cranpose_ui::{
    BasicTextFieldOptions, BasicTextFieldWithOptions, Box, BoxSpec, Column, ColumnSpec,
    FocusRequester, Modifier, Size,
};

#[path = "support/graph_renderer.rs"]
mod graph_renderer;
#[path = "support/ledger_alloc.rs"]
mod ledger_alloc;
use graph_renderer::GraphRenderer;
use ledger_alloc::{LEDGER, LedgerRegion, PhaseCalls};

const LINES: usize = 300;
const VIEWPORT: (u32, u32) = (480, 640);

#[derive(Clone, Copy, PartialEq, Eq)]
enum BenchMode {
    Redraw,
    Edit,
    // The wheel moves the text of the field up and down.
    Pan,
    // The same with all of the text selected.
    PanSelected,
}

#[derive(Clone, Copy)]
struct Note {
    lines: usize,
    // Whether the text is one line and not many.
    one_line: bool,
}

struct BenchArgs {
    warmup: usize,
    frames: usize,
    mode: BenchMode,
    note: Note,
    steady_ledger: bool,
}

impl BenchArgs {
    fn parse() -> Self {
        let mut out = Self {
            warmup: 16,
            frames: 60,
            mode: BenchMode::Redraw,
            note: Note {
                lines: LINES,
                one_line: false,
            },
            steady_ledger: false,
        };
        for arg in std::env::args().skip(1) {
            if arg == "--steady-ledger" {
                out.steady_ledger = true;
            } else if arg == "--case=edit" {
                out.mode = BenchMode::Edit;
            } else if arg == "--case=pan" {
                out.mode = BenchMode::Pan;
            } else if arg == "--case=pan_selected" {
                out.mode = BenchMode::PanSelected;
            } else if arg == "--one-line" {
                out.note.one_line = true;
            } else if let Some(n) = arg.strip_prefix("--warmup=") {
                out.warmup = n.parse().expect("valid --warmup");
            } else if let Some(n) = arg.strip_prefix("--lines=") {
                out.note.lines = n.parse().expect("valid --lines");
            } else if let Some(n) = arg.strip_prefix("--frames=") {
                out.frames = n.parse().expect("valid --frames");
            }
        }
        out
    }
}

fn note_body(note: Note) -> String {
    (0..note.lines)
        .map(|i| format!("line {i:03}: alpha beta gamma delta"))
        .collect::<Vec<_>>()
        .join(if note.one_line { " " } else { "\n" })
}

fn compose_multiline_note(
    focus: &FocusRequester,
    tick_slot: &Rc<Cell<Option<MutableState<usize>>>>,
    state_slot: &Rc<Cell<Option<TextFieldState>>>,
    note: Note,
) {
    let tick = rememberMutableStateOf(|| 0usize);
    let field = remember(|| TextFieldState::new(note_body(note))).with(|s| *s);
    tick_slot.set(Some(tick));
    state_slot.set(Some(field));
    let focus = focus.clone();
    Column(
        Modifier::empty().size(Size::new(VIEWPORT.0 as f32, VIEWPORT.1 as f32)),
        ColumnSpec::default(),
        move || {
            let marker_w = if tick.get().is_multiple_of(2) {
                4.0
            } else {
                5.0
            };
            Box(
                Modifier::empty().size_points(marker_w, 4.0),
                BoxSpec::default(),
                || {},
            );
            BasicTextFieldWithOptions(
                field,
                Modifier::empty()
                    .size(Size::new(440.0, 580.0))
                    .focus_requester(&focus),
                BasicTextFieldOptions {
                    line_limits: if note.one_line {
                        TextFieldLineLimits::SingleLine
                    } else {
                        TextFieldLineLimits::MultiLine {
                            min_lines: 1,
                            max_lines: note.lines + 32,
                        }
                    },
                    ..BasicTextFieldOptions::default()
                },
            );
        },
    );
}

fn step_once(
    shell: &mut AppShell<GraphRenderer>,
    tick: MutableState<usize>,
    field: TextFieldState,
    mode: BenchMode,
    step: usize,
) {
    // The caret shows before the first step: at the end of the text, and at its
    // start once all of it is selected.
    let away = match mode {
        BenchMode::Pan => 24.0,
        BenchMode::PanSelected => -24.0,
        BenchMode::Redraw | BenchMode::Edit => 0.0,
    };
    if away != 0.0 {
        let lines = if step % 32 < 16 { away } else { -away };
        assert!(
            shell.pointer_scrolled(0.0, lines),
            "the field takes the wheel"
        );
    }
    shell.app_context().enter(|| match mode {
        BenchMode::Redraw => tick.set(step),
        BenchMode::Pan | BenchMode::PanSelected => {}
        BenchMode::Edit => {
            field.edit(|buffer| {
                let len = buffer.len();
                if step.is_multiple_of(2) {
                    buffer.place_cursor_before_char(len);
                    buffer.insert("!");
                } else if len > 0 {
                    buffer.delete(cranpose_foundation::text::TextRange::new(len - 1, len));
                }
            });
        }
    });
    shell.update();
    let geom = shell
        .ime_caret_geometry()
        .expect("focused field exposes caret geometry");
    black_box(geom);
}

#[inline(never)]
fn steady_frames(
    shell: &mut AppShell<GraphRenderer>,
    tick: MutableState<usize>,
    field: TextFieldState,
    mode: BenchMode,
    frames: usize,
) {
    for step in 0..frames {
        step_once(shell, tick, field, mode, step);
    }
}

fn main() {
    let args = BenchArgs::parse();
    let start_region = LedgerRegion::new();
    let focus = FocusRequester::new();
    let tick_slot = Rc::new(Cell::new(None));
    let state_slot = Rc::new(Cell::new(None));
    let (focus_in, tick_in, state_in) =
        (focus.clone(), Rc::clone(&tick_slot), Rc::clone(&state_slot));
    let mut shell = AppShell::new_with_size(
        GraphRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || compose_multiline_note(&focus_in, &tick_in, &state_in, args.note),
        VIEWPORT,
        (VIEWPORT.0 as f32, VIEWPORT.1 as f32),
    );
    shell.update();
    shell.app_context().enter(|| {
        focus.request_focus().expect("focus multiline field");
    });
    shell.update();
    let _hovered: bool = shell.set_cursor(200.0, 300.0);
    let tick = tick_slot.get().expect("tick state captured");
    let field = state_slot.get().expect("field state captured");
    if args.mode == BenchMode::PanSelected {
        shell.app_context().enter(|| {
            field.edit(TextFieldBuffer::select_all);
        });
        shell.update();
    }
    let PhaseCalls {
        stats: started,
        realloc_kept: start_kept,
    } = start_region.change();

    for step in 0..args.warmup {
        step_once(&mut shell, tick, field, args.mode, step);
    }

    let steady_region = LedgerRegion::new();
    let t0 = Instant::now();
    steady_frames(&mut shell, tick, field, args.mode, args.frames);
    let elapsed = t0.elapsed().as_nanos();
    let PhaseCalls {
        stats: steady,
        realloc_kept: steady_kept,
    } = steady_region.change();
    black_box(&mut shell);

    if args.steady_ledger {
        std::mem::forget(shell);
        let held = LEDGER.stats();
        let live_bytes = held.bytes_allocated as i128 - held.bytes_deallocated as i128;
        println!(
            "steady_frames warmup={} frames={} start_malloc={} start_realloc={} \
             start_free={} start_realloc_kept={start_kept} nodes=0 malloc={} realloc={} free={} \
             realloc_kept={steady_kept} live_bytes={live_bytes}",
            args.warmup,
            args.frames,
            started.allocations,
            started.reallocations,
            started.deallocations,
            steady.allocations,
            steady.reallocations,
            steady.deallocations,
        );
    } else {
        let frames_u128 = args.frames.max(1) as u128;
        let mode = match args.mode {
            BenchMode::Redraw => "redraw",
            BenchMode::Edit => "edit",
            BenchMode::Pan => "pan",
            BenchMode::PanSelected => "pan_selected",
        };
        println!(
            "{{\"benchmark\":\"multiline_ime_geometry\",\"case\":\"{mode}\",\"lines\":{},\"frames\":{},\"allocations\":{},\"reallocations\":{},\"deallocations\":{},\"elapsed_ns\":{elapsed},\"ns_per_frame\":{}}}",
            if args.note.one_line {
                1
            } else {
                args.note.lines
            },
            args.frames,
            steady.allocations,
            steady.reallocations,
            steady.deallocations,
            elapsed / frames_u128,
        );
    }
}
