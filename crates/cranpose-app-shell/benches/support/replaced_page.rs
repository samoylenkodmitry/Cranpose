use std::rc::Rc;

use cranpose_core::{rememberMutableStateOf, with_key};
use cranpose_macros::composable;
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, Modifier, Text, TextStyle,
    text::{SpanStyle, TextUnit},
};

use super::{ChurnPage, StepHandle};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Parents(usize),
    Children,
    Styles,
}

#[composable]
pub(super) fn ReplacedPageRoot(handle: Rc<StepHandle>, contents: Page) {
    let page = rememberMutableStateOf(|| 0usize);
    handle.set(Some(page));
    Box(Modifier::empty(), BoxSpec::default(), move || {
        with_key(&page.get(), || match contents {
            // Four children need a list. Each page takes the parents of
            // an earlier page from the recycle pool.
            Page::Parents(count) => {
                for _ in 0..count {
                    Box(Modifier::empty(), BoxSpec::default(), || ChurnPage(4));
                }
            }
            // One page creates all its children under the same parent.
            Page::Children => ChurnPage(4096),
            Page::Styles => {
                for card in 0..64_u8 {
                    TypeSamples(card % 4);
                }
            }
        });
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
