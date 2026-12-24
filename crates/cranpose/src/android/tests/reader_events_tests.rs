//! The events that a service gets as a person moves through a page.

use std::{cell::RefCell, time::Duration};

use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_foundation::text::TextFieldState;
use cranpose_ui::{
    BasicTextField, Box, BoxSpec, Column, ColumnSpec, FocusRequester, Modifier, ScrollState, Text,
    TextStyle, composable,
};

use super::ReaderEvent;
use crate::android::{
    reader_page::ReaderPage,
    reader_tree::{HostNews, Reach, Reader},
};

#[derive(Clone)]
struct Page {
    pane: MutableState<Option<&'static str>>,
    scroll: ScrollState,
    fields: [(TextFieldState, FocusRequester); 2],
}

thread_local! {
    static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
}

#[composable]
fn PageContent() {
    let page = remember(|| Page {
        pane: mutableStateOf(None),
        scroll: ScrollState::new(0.0),
        fields: ["one", "two"].map(|text| (TextFieldState::new(text), FocusRequester::new())),
    })
    .with(Page::clone);
    PAGE.set(Some(page.clone()));
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        if let Some(title) = page.pane.get() {
            Box(
                Modifier::empty().pane_title(title).size_points(40.0, 10.0),
                BoxSpec::default(),
                || {},
            );
        }
        Column(
            Modifier::empty()
                .height(100.0)
                .vertical_scroll(page.scroll.clone(), false),
            ColumnSpec::default(),
            || {
                Box(
                    Modifier::empty().size_points(40.0, 400.0),
                    BoxSpec::default(),
                    || {},
                );
                Text("Below", Modifier::empty(), TextStyle::default());
            },
        );
        for (state, focus) in page.fields.clone() {
            BasicTextField(
                state,
                Modifier::empty()
                    .focus_requester(&focus)
                    .width(200.0)
                    .height(40.0),
                TextStyle::default(),
            );
        }
    });
}

type Service = ReaderPage<Page>;

impl Service {
    fn new() -> Self {
        Self::shown(PageContent, || PAGE.take())
    }

    // A service that read the page once.
    fn reading() -> Self {
        let mut service = Self::new();
        service.page.pane.set(Some("Library"));
        service.shell.update();
        let first = service.heard(HostNews {
            asked: true,
            ..HostNews::default()
        });
        assert_eq!(first, (Some(Reach::Whole), Vec::new()), "a first tree");
        service
    }

    fn heard(&mut self, news: HostNews) -> (Option<Reach>, Vec<ReaderEvent>) {
        let due = self
            .tree
            .due(&mut self.shell, 1.0, self.now, Reader::Service, news)
            .expect("each control has one identity");
        assert!(due.announcements.is_empty(), "events say it all");
        due.update.map_or((None, Vec::new()), |(reach, update)| {
            (Some(reach), events(&update.events))
        })
    }

    // What the service hears after `change`.
    fn hears(&mut self, change: impl FnOnce(&Page)) -> Vec<ReaderEvent> {
        let page = self.page.clone();
        self.shell.app_context().enter(|| change(&page));
        self.shell.update();
        self.now += Duration::from_secs(5);
        self.heard(HostNews::default()).1
    }
}

fn events(mut bytes: &[u8]) -> Vec<ReaderEvent> {
    fn number(bytes: &mut &[u8]) -> i32 {
        let (word, rest) = bytes.split_first_chunk().expect("a number");
        *bytes = rest;
        i32::from_le_bytes(*word)
    }
    fn text(bytes: &mut &[u8]) -> String {
        let length = usize::try_from(number(bytes)).expect("a length");
        let (text, rest) = bytes.split_at(length);
        *bytes = rest;
        String::from_utf8(text.to_vec()).expect("UTF-8 text")
    }
    let mut events = Vec::new();
    while !bytes.is_empty() {
        let kind = number(&mut bytes);
        assert!(number(&mut bytes) > 0, "the id of a control");
        events.push(match kind {
            0 => ReaderEvent::Focused,
            1 => ReaderEvent::Scrolled {
                at: [number(&mut bytes), number(&mut bytes)],
                end: [number(&mut bytes), number(&mut bytes)],
            },
            2 => ReaderEvent::PaneTitle(text(&mut bytes)),
            3 => ReaderEvent::PaneDisappeared(text(&mut bytes)),
            4 => ReaderEvent::PaneAppeared(text(&mut bytes)),
            kind => panic!("no event has the kind {kind}"),
        });
    }
    events
}

#[test]
fn a_service_hears_a_pane_open_change_its_title_and_close() {
    let mut service = Service::reading();
    assert_eq!(
        service.hears(|page| page.pane.set(Some("Search"))),
        [ReaderEvent::PaneTitle("Search".into())]
    );
    assert_eq!(
        service.hears(|page| page.pane.set(None)),
        [ReaderEvent::PaneDisappeared("Search".into())]
    );
    assert_eq!(
        service.hears(|page| page.pane.set(Some("Player"))),
        [ReaderEvent::PaneAppeared("Player".into())]
    );
}

#[test]
fn a_service_hears_how_far_a_list_moved() {
    let mut service = Service::reading();
    let heard = service.hears(|page| page.scroll.scroll_to(30.0));
    let [ReaderEvent::Scrolled { at, end }] = heard[..] else {
        panic!("{heard:?}");
    };
    assert_eq!(at, [0, 30]);
    assert_eq!(end[0], 0);
    assert!(end[1] >= 300, "{end:?}");
    assert_eq!(service.hears(|_| ()), []);
}

#[test]
fn a_service_hears_which_control_took_focus() {
    let mut service = Service::reading();
    for field in [0, 1] {
        assert_eq!(
            service.hears(|page| page.fields[field].1.request_focus()),
            [ReaderEvent::Focused],
            "field {field}"
        );
    }
}

#[test]
fn a_service_that_reads_nothing_hears_which_control_took_focus() {
    let mut service = Service::new();
    assert_eq!(
        service.heard(HostNews::default()),
        (Some(Reach::Focused), Vec::new())
    );
    for field in [0, 1] {
        assert_eq!(
            service.hears(|page| page.fields[field].1.request_focus()),
            [ReaderEvent::Focused],
            "field {field}"
        );
    }
    assert_eq!(
        service.hears(|page| page.pane.set(Some("Search"))),
        [],
        "the app walks no tree for it"
    );
}
