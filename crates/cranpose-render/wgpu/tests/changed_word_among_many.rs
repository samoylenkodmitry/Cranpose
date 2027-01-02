//! Many small texts and boxes share one parent, and a few of them change a
//! frame: a word takes another colour or another length, moves, or leaves the
//! area in which its parent drew before. The frame that draws the changed part
//! over the kept picture equals the frame drawn whole.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_render_wgpu::{FrameDamage, WgpuRenderer};
use cranpose_ui::{
    BasicText, Box, BoxSpec, Color, GraphicsLayer, Modifier, Size, TextOverflow, TextStyle,
    composable,
    text::{SpanStyle, TextUnit},
    widgets::{FlowRow, FlowSpec},
};

use crate::support::{
    self,
    page_pair::{
        KeptFrameMode, SWAPCHAIN_PARITY_FORMAT, SWAPCHAIN_PARITY_FRAME, SwapchainParityTargets,
    },
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 260;
const SCALES: [(f32, u32, u32); 3] = [(1.0, WIDTH, HEIGHT), (1.5, 480, 390), (2.0, 640, 520)];
const WORDS: usize = 60;
const STEPS: usize = 28;
const INK: Color = Color(0.9, 0.92, 0.96, 1.0);
const SPOKEN: Color = Color(0.2, 0.7, 1.0, 1.0);

// How the parent of the words lies on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holder {
    Plain,
    // Its content box starts past its corner.
    Padded,
    // A layer moves it by a part of a pixel.
    Translated,
    // It cuts its words.
    Clipped,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    spoken: bool,
    // How many letters of the word show.
    letters: usize,
    // Whether the word draws on past its own narrow box.
    overflows: bool,
    offset: (f32, f32),
}

const STILL: Look = Look {
    spoken: false,
    letters: 4,
    overflows: false,
    offset: (0.0, 0.0),
};

#[derive(Clone, Copy, PartialEq)]
struct Page {
    words: [MutableState<Look>; WORDS],
    inset: MutableState<f32>,
}

#[composable]
fn Word(index: usize, look: MutableState<Look>) {
    let look = look.get();
    let place = Modifier::empty().offset(look.offset.0, look.offset.1);
    let color = if look.spoken { SPOKEN } else { INK };
    // Every fifth word is a box, which draws a fill and no glyphs.
    if index % 5 == 4 {
        Box(
            place
                .size(Size::new(6.0 * look.letters as f32, 11.0))
                .background(color),
            BoxSpec::default(),
            || {},
        );
        return;
    }
    let place = if look.overflows {
        place.size(Size::new(9.0, 12.0))
    } else {
        place
    };
    BasicText(
        "wordily"[..look.letters].to_string(),
        place,
        TextStyle {
            span_style: SpanStyle {
                color: Some(color),
                font_size: TextUnit::Sp(9.0),
                ..SpanStyle::default()
            },
            ..TextStyle::default()
        },
        if look.overflows {
            TextOverflow::Visible
        } else {
            TextOverflow::Clip
        },
        false,
        1,
        1,
    );
}

#[composable]
fn WordsPage(holder: Holder, page: Page) {
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(Color(0.08, 0.09, 0.12, 1.0)),
        BoxSpec::default(),
        move || {
            let place = Modifier::empty().offset(20.0, 40.0).width(240.0);
            let place = match holder {
                Holder::Plain => place,
                Holder::Padded => place.padding_each(page.inset.get(), 3.5, 0.0, 0.0),
                Holder::Translated => place.graphics_layer(|| GraphicsLayer {
                    translation_x: 3.25,
                    translation_y: -2.5,
                    ..GraphicsLayer::default()
                }),
                Holder::Clipped => place.height(70.0).clip_to_bounds(),
            };
            FlowRow(
                place,
                FlowSpec::default()
                    .main_axis_spacing(5.0)
                    .cross_axis_spacing(2.0),
                move || {
                    for (index, look) in page.words.into_iter().enumerate() {
                        Word(index, look);
                    }
                },
            );
        },
    );
}

// The words that `step` changes and how they look from then on.
fn changes(step: usize) -> Vec<(usize, Look)> {
    let word = |nth: usize| (step * 23 + nth * 31) % WORDS;
    let first = word(0);
    match step % 7 {
        // Two words far from each other take a colour.
        0 | 1 => (0..2)
            .map(|nth| {
                (
                    word(nth),
                    Look {
                        spoken: step % 2 == 0,
                        ..STILL
                    },
                )
            })
            .collect(),
        // A longer word pushes the words after it.
        2 => vec![(
            first,
            Look {
                letters: 7,
                ..STILL
            },
        )],
        // Words leave the area in which their parent drew before, on two sides.
        3 => vec![
            (
                first,
                Look {
                    offset: (30.0, 150.0),
                    ..STILL
                },
            ),
            (
                word(1),
                Look {
                    offset: (-35.0, -32.0),
                    ..STILL
                },
            ),
        ],
        // One of them comes back while another moves by a part of a pixel.
        4 => vec![
            ((first + WORDS - 23) % WORDS, STILL),
            (
                word(1),
                Look {
                    offset: (0.4, 0.6),
                    ..STILL
                },
            ),
        ],
        5 => vec![(
            first,
            Look {
                overflows: true,
                letters: 7,
                ..STILL
            },
        )],
        _ => vec![(
            first,
            Look {
                overflows: true,
                letters: 7,
                spoken: true,
                ..STILL
            },
        )],
    }
}

struct Harness {
    shell: AppShell<WgpuRenderer>,
    page: Page,
    targets: SwapchainParityTargets,
}

impl Harness {
    fn new(
        renderer: WgpuRenderer,
        holder: Holder,
        (scale, buffer_width, buffer_height): (f32, u32, u32),
    ) -> Self {
        let targets = SwapchainParityTargets::new(
            &renderer,
            (buffer_width, buffer_height),
            SWAPCHAIN_PARITY_FORMAT,
        );
        let slot = Rc::new(RefCell::new(None::<Page>));
        let capture = Rc::clone(&slot);
        let shell = AppShell::new_with_size_and_density(
            renderer,
            location_key(file!(), line!(), column!()),
            move || {
                let page = remember(|| Page {
                    words: std::array::from_fn(|_| mutableStateOf(STILL)),
                    inset: mutableStateOf(6.0),
                })
                .with(|page| *page);
                *capture.borrow_mut() = Some(page);
                WordsPage(holder, page);
            },
            (buffer_width, buffer_height),
            (WIDTH as f32, HEIGHT as f32),
            scale,
        );
        let page = slot.borrow().expect("the page remembers its words");
        Self {
            shell,
            page,
            targets,
        }
    }

    // Changes the words of `step`. Returns whether one of them drew or draws
    // past its own box, by how much no one knows.
    fn change(&mut self, step: usize) -> bool {
        let page = self.page;
        self.shell.debug_enter_app_context(|| {
            // The padding alone moves the words at some steps.
            if step % 9 == 8 {
                page.inset.set(6.0 + step as f32 / 4.0);
            }
            let mut overflows = false;
            for (word, look) in changes(step) {
                overflows |= look.overflows || page.words[word].get().overflows;
                page.words[word].set(look);
            }
            overflows
        })
    }

    fn draw(&mut self, label: &str, mode: KeptFrameMode) -> FrameDamage {
        self.targets
            .draw_and_compare(&mut self.shell, SWAPCHAIN_PARITY_FRAME, label, mode)
            .damage
    }
}

fn assert_kept_frames_equal_whole_ones(holder: Holder) {
    for size in SCALES {
        let Some((_lock, renderer)) =
            support::headless_renderer_parts_with_display_format(SWAPCHAIN_PARITY_FORMAT)
                .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
                .ok()
        else {
            return;
        };
        let mut harness = Harness::new(renderer, holder, size);
        harness.draw(
            &format!("{holder:?} at {} whole", size.0),
            KeptFrameMode::Fresh,
        );
        for step in 0..STEPS {
            let overflows = harness.change(step);
            let label = format!("{holder:?} at {} step {step}", size.0);
            let damage = harness.draw(&label, KeptFrameMode::Kept);
            let any = overflows && holder != Holder::Clipped;
            assert!(
                any || matches!(damage, FrameDamage::Part(_)),
                "{label}: a few words change a part of the window, not {damage:?}"
            );
        }
    }
}

#[test]
fn words_of_a_plain_row_change_alone() {
    assert_kept_frames_equal_whole_ones(Holder::Plain);
}

#[test]
fn words_past_a_padding_change_alone() {
    assert_kept_frames_equal_whole_ones(Holder::Padded);
}

#[test]
fn words_of_a_moved_layer_change_alone() {
    assert_kept_frames_equal_whole_ones(Holder::Translated);
}

#[test]
fn words_of_a_clipped_row_change_alone() {
    assert_kept_frames_equal_whole_ones(Holder::Clipped);
}
