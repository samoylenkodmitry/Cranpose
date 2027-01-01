//! What a service holds of the app before and after it reads.

use std::{cell::RefCell, time::Duration};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_foundation::text::TextFieldState;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    BasicTextField, Column, ColumnSpec, FocusRequester, Key, KeyEvent, LiveRegionMode, Modifier,
    Text, TextStyle, composable,
};
use web_time::Instant;

use super::{Due, HostNews, Reach, Reader, ReaderTree};
use crate::{
    accessibility::{AccessibilitySnapshot, snapshot_if_changed},
    android::accessibility_wire::WindowPixels,
};

const FIELD_TEXT: &str = "blue";

#[derive(Clone)]
struct Page {
    count: MutableState<i32>,
    field: TextFieldState,
    focus: FocusRequester,
}

thread_local! {
    static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
}

// A build without a font gives a text no size, and no reader hears of it.
fn line() -> Modifier {
    Modifier::empty().width(200.0).height(12.0)
}

#[composable]
fn PageContent() {
    let page = remember(|| Page {
        count: mutableStateOf(0),
        field: TextFieldState::new(FIELD_TEXT),
        focus: FocusRequester::new(),
    })
    .with(Page::clone);
    PAGE.set(Some(page.clone()));
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        for row in 0..20 {
            Text(format!("Row {row}"), line(), TextStyle::default());
        }
        Text(
            format!("Count {}", page.count.get()),
            line().live_region(LiveRegionMode::Polite),
            TextStyle::default(),
        );
        BasicTextField(
            page.field,
            Modifier::empty()
                .focus_requester(&page.focus)
                .width(200.0)
                .height(40.0),
            TextStyle::default(),
        );
    });
}

struct Host {
    shell: AppShell<WgpuRenderer>,
    page: Page,
    tree: ReaderTree,
    now: Instant,
}

impl Host {
    fn new() -> Self {
        let mut shell = AppShell::new(
            WgpuRenderer::new(&[]),
            location_key(file!(), line!(), column!()),
            PageContent,
        );
        shell.set_buffer_size(320, 900);
        shell.set_viewport(320.0, 900.0);
        shell.update();
        let page = PAGE.take().expect("the page composed");
        Self {
            shell,
            page,
            tree: ReaderTree::new(),
            now: Instant::now(),
        }
    }

    // What the app sends to its host now.
    fn due(&mut self, reader: Reader, news: HostNews) -> Due {
        let window = WindowPixels {
            density: 1.0,
            left: 0.0,
            top: 0.0,
        };
        self.tree
            .due(&mut self.shell, window, self.now, reader, news)
            .expect("each control has one identity")
    }

    fn sync(&mut self, reader: Reader, news: HostNews) -> Option<Reach> {
        self.due(reader, news).update.map(|(reach, _)| reach)
    }

    // The texts that the app has the host read out now.
    fn read_out(&mut self, reader: Reader, news: HostNews) -> Vec<String> {
        self.due(reader, news)
            .announcements
            .into_iter()
            .map(|announcement| announcement.text)
            .collect()
    }

    // The same after `seconds` in which the count changed.
    fn sync_after(&mut self, seconds: f32, reader: Reader) -> Option<Reach> {
        self.now += Duration::from_secs_f32(seconds);
        self.page.count.set(self.page.count.get() + 1);
        self.shell.update();
        self.sync(reader, HostNews::default())
    }

    fn labels(&self) -> Vec<&str> {
        self.tree
            .published()
            .elements
            .iter()
            .map(|element| element.label.as_str())
            .collect()
    }

    // What a reader finds in the app's tree now.
    fn screen(&mut self) -> Vec<String> {
        snapshot_if_changed(
            &mut self.shell,
            &mut None,
            &mut AccessibilitySnapshot::default(),
        )
        .expect("a first snapshot")
        .into_iter()
        .map(|element| element.label)
        .collect()
    }
}

const ASKED: HostNews = HostNews {
    read: false,
    asked: true,
    lost: false,
};

#[test]
fn a_service_that_never_reads_learns_of_changes_and_holds_no_tree() {
    let mut host = Host::new();
    assert_eq!(
        host.sync(Reader::Service, HostNews::default()),
        Some(Reach::Focused)
    );
    assert!(host.labels().is_empty());
    assert_eq!(
        host.sync(Reader::Service, HostNews::default()),
        None,
        "nothing changed"
    );
    // Each unread update doubles the wait for the next one, to 4 seconds.
    for (seconds, sent) in [
        (0.5, None),
        (0.6, Some(Reach::Focused)),
        (1.5, None),
        (0.6, Some(Reach::Focused)),
        (3.5, None),
        (0.6, Some(Reach::Focused)),
        (3.5, None),
        (0.6, Some(Reach::Focused)),
    ] {
        assert_eq!(host.sync_after(seconds, Reader::Service), sent, "{seconds}");
        assert!(host.labels().is_empty());
    }
    assert_eq!(host.tree.wake_deadline(), None, "an idle app sleeps");
    assert!(!host.shell.semantics_active(), "nobody reads semantics");
}

#[test]
fn the_first_read_gives_the_whole_screen_and_later_changes_follow_it() {
    let mut host = Host::new();
    host.sync(Reader::Service, HostNews::default());
    assert_eq!(host.sync(Reader::Service, ASKED), Some(Reach::Whole));
    let screen = host.screen();
    assert_eq!(screen.len(), 22);
    assert_eq!(host.labels(), screen);

    assert_eq!(host.sync_after(0.2, Reader::Service), Some(Reach::Whole));
    assert!(host.labels().contains(&"Count 1"));
    let screen = host.screen();
    assert_eq!(host.labels(), screen);
}

#[test]
fn a_screen_reader_gets_the_whole_screen_before_it_reads() {
    let mut host = Host::new();
    assert_eq!(
        host.sync(Reader::TouchExplorer, HostNews::default()),
        Some(Reach::Whole)
    );
    assert_eq!(host.labels().len(), 22);
}

#[test]
fn a_change_is_read_out_and_the_first_whole_screen_is_not() {
    let mut host = Host::new();
    host.sync(Reader::Service, HostNews::default());
    let nothing: [&str; 0] = [];
    assert_eq!(host.read_out(Reader::Service, ASKED), nothing);
    host.now += Duration::from_millis(200);
    host.page.count.set(1);
    host.shell.update();
    assert_eq!(
        host.read_out(Reader::Service, HostNews::default()),
        ["Count 1"]
    );
}

#[test]
fn a_service_that_never_reads_hears_the_focused_field_at_once() {
    let mut host = Host::new();
    host.sync(Reader::Service, HostNews::default());
    let field = host.page.field;
    host.shell.app_context().enter(|| {
        host.page
            .focus
            .request_focus()
            .expect("the field is on the page");
    });
    host.shell.update();
    assert_eq!(
        host.sync(Reader::Service, HostNews::default()),
        Some(Reach::Focused)
    );
    let held = |host: &Host| {
        let published = host.tree.published();
        assert_eq!(published.elements.len(), 1);
        (
            published.ids[0],
            published.elements[0].focused,
            published.elements[0].details().value.clone(),
        )
    };
    let (id, focused, value) = held(&host);
    assert!(focused);
    assert_eq!(value.as_deref(), Some(FIELD_TEXT));

    host.shell
        .on_key_event(&KeyEvent::key_down(Key::Unknown, "!"));
    host.shell.update();
    assert_eq!(field.text(), "blue!", "a person types");
    assert_eq!(
        host.sync(Reader::Service, HostNews::default()),
        Some(Reach::Focused),
        "an edit does not wait for the interval"
    );
    assert_eq!(held(&host), (id, true, Some("blue!".into())));

    assert_eq!(host.sync(Reader::Service, ASKED), Some(Reach::Whole));
    let published = host.tree.published();
    assert_eq!(published.elements.len(), 22);
    let field = published
        .element(id)
        .expect("the field keeps the id that its events named");
    assert!(field.focused);
}

#[test]
fn a_service_that_comes_back_holds_no_tree_until_it_reads() {
    let mut host = Host::new();
    host.sync(Reader::Service, ASKED);
    assert_eq!(host.labels().len(), 22);
    assert_eq!(host.sync(Reader::None, HostNews::default()), None);
    assert!(!host.shell.semantics_active(), "no service is left");
    assert_eq!(
        host.sync(Reader::Service, HostNews::default()),
        Some(Reach::Focused)
    );
    assert!(host.labels().is_empty());
}

#[test]
fn a_host_that_asks_gets_the_tree_also_when_the_app_sent_it_before() {
    let mut host = Host::new();
    host.sync(Reader::Service, ASKED);
    assert_eq!(host.sync(Reader::Service, HostNews::default()), None);
    assert_eq!(host.sync(Reader::Service, ASKED), Some(Reach::Whole));
}

#[test]
fn a_read_before_the_first_frame_gets_the_screen_and_the_frame_moves_it() {
    let mut host = Host::new();
    host.shell = AppShell::new(
        WgpuRenderer::new(&[]),
        location_key(file!(), line!(), column!()),
        PageContent,
    );
    assert_eq!(host.sync(Reader::Service, ASKED), Some(Reach::Whole));
    assert_eq!(host.labels().len(), 22);

    host.shell.set_buffer_size(320, 900);
    host.shell.set_viewport(320.0, 900.0);
    host.page = PAGE.take().expect("the page composed");
    host.sync_after(0.2, Reader::Service);
    let screen = host.screen();
    assert_eq!(host.labels(), screen);
    assert!(screen.iter().any(|label| label == "Count 1"));
}
