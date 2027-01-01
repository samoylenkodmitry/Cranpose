use std::rc::Rc;

use cranpose_core::{LaunchedEffect, MutableState, rememberMutableStateOf, with_key};
use cranpose_macros::composable;
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, LayoutModifierMeasureResult, Modifier, Size, Spacer, Text,
    TextStyle,
    text::{SpanStyle, TextUnit},
};

use super::{ChurnPage, StepHandle};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Parents(usize),
    Children,
    MeasureReaders,
    OneReaderLeaves,
    FrameEffects,
    Styles,
}

#[composable]
pub(super) fn ReplacedPageRoot(handle: Rc<StepHandle>, contents: Page) {
    let page = rememberMutableStateOf(|| 0usize);
    let width = rememberMutableStateOf(|| 8.0_f32);
    handle.set(Some(page));
    Box(Modifier::empty(), BoxSpec::default(), move || {
        let step = page.get();
        // One case keeps its page.
        let shown = if contents == Page::OneReaderLeaves {
            0
        } else {
            step
        };
        with_key(&shown, || match contents {
            // Four children need a list. Each page takes the parents of
            // an earlier page from the recycle pool.
            Page::Parents(count) => {
                for _ in 0..count {
                    Box(Modifier::empty(), BoxSpec::default(), || ChurnPage(4));
                }
            }
            // One page creates all its children under the same parent.
            Page::Children => ChurnPage(4096),
            // Each measure of a page reads the same state.
            Page::MeasureReaders => {
                for _ in 0..4096 {
                    AsWideAs(width);
                }
            }
            // One item leaves and the one that left before comes back.
            Page::OneReaderLeaves => {
                for item in (0..4096_usize).filter(|item| *item != step % 4096) {
                    with_key(&item, || AsWideAs(width));
                }
            }
            // Each effect of a page waits for the next frame.
            Page::FrameEffects => {
                for _ in 0..1024 {
                    FrameEffect();
                }
            }
            Page::Styles => {
                for card in 0..64_u8 {
                    TypeSamples(card % 4);
                }
            }
        });
    });
}

#[composable]
fn AsWideAs(width: MutableState<f32>) {
    Spacer(Modifier::empty().layout(move |_, measurable, constraints| {
        let content = measurable.measure(constraints);
        LayoutModifierMeasureResult::new(Size::new(width.get(), content.height()), 0.0, 0.0)
    }));
}

#[composable]
fn FrameEffect() {
    LaunchedEffect((), async |scope| {
        loop {
            scope.with_frame_nanos(|_| ()).await;
        }
    });
}

// Every card shows the same fifteen sizes under one of four headings.
#[composable]
fn TypeSamples(heading: u8) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        for size in std::iter::once(23 + heading).chain(8..23) {
            Text(
                "Sample",
                Modifier::empty(),
                TextStyle::from_span_style(SpanStyle {
                    font_size: TextUnit::Sp(f32::from(size)),
                    ..Default::default()
                }),
            );
        }
    });
}
