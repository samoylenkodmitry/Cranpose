use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
};

use cranpose::{AppLauncher, embedded_view::EmbeddedView, prelude::*};
use cranpose_services::{
    ClipboardBackend, ClipboardCapabilities, ClipboardData, ClipboardError, ClipboardObserver,
    IncomingContent, observe_clipboard_pastes, set_platform_clipboard_service,
};
use cranpose_ui::{
    BasicTextField, FocusRequester, Key, KeyEvent, Modifiers, TextEditingPlatform, TextFieldState,
    clipboard_session::{PlatformClipboard, set_platform_clipboard},
    set_text_editing_platform,
};

// The clipboard service and the paste observers belong to the process.
static CLIPBOARD: Mutex<()> = Mutex::new(());

struct Copied(ClipboardData);

impl ClipboardBackend for Copied {
    fn capabilities(&self) -> ClipboardCapabilities {
        ClipboardCapabilities::full_sync()
    }

    fn read(&self) -> Result<ClipboardData, ClipboardError> {
        Ok(self.0.clone())
    }
}

struct Text(RefCell<Option<String>>);

impl PlatformClipboard for Text {
    fn write_text(&self, text: &str) {
        *self.0.borrow_mut() = Some(text.to_owned());
    }

    fn read_text(&self) -> Option<String> {
        self.0.borrow().clone()
    }
}

struct App {
    view: EmbeddedView,
    field: FocusRequester,
    pastes: Arc<Mutex<Vec<ClipboardData>>>,
    _observer: ClipboardObserver,
}

impl App {
    // Checks an app with a text field and a paste observer, after `copied`
    // was copied elsewhere.
    fn after_copying(copied: ClipboardData, check: impl FnOnce(&mut Self)) {
        let _clipboard = CLIPBOARD.lock().unwrap_or_else(PoisonError::into_inner);
        check(&mut Self::new(copied));
    }

    fn new(copied: ClipboardData) -> Self {
        let field = FocusRequester::new();
        let requester = field.clone();
        let mut view = AppLauncher::new()
            .create_embedded_view(200, 100, 1.0, move || {
                let state = remember(|| TextFieldState::new("")).with(|state| *state);
                BasicTextField(
                    state,
                    Modifier::empty()
                        .width(160.0)
                        .height(40.0)
                        .focus_requester(&requester),
                    Default::default(),
                );
            })
            .expect("GPU embedded component");
        view.draw(&mut Vec::new()).expect("first frame");
        view.shell().app_context().enter(|| {
            set_text_editing_platform(TextEditingPlatform::Standard);
            set_platform_clipboard(Rc::new(Text(RefCell::new(copied.text.clone()))));
        });
        set_platform_clipboard_service(Arc::new(Copied(copied)));
        let pastes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&pastes);
        Self {
            view,
            field,
            pastes,
            _observer: observe_clipboard_pastes(move |data| {
                sink.lock().expect("pastes").push(data);
            }),
        }
    }

    fn focus_field(&self) {
        self.field
            .request_focus()
            .expect("the field takes the focus");
    }

    fn press(&mut self, key: Key, text: &str) -> bool {
        self.view
            .shell()
            .on_key_event(&KeyEvent::key_down_with_modifiers(
                key,
                text,
                Modifiers {
                    ctrl: true,
                    ..Modifiers::NONE
                },
            ))
    }

    fn field_text(&mut self) -> Option<String> {
        self.view.shell().ime_editor_state().map(|state| state.text)
    }

    fn pastes(&self) -> Vec<ClipboardData> {
        self.pastes.lock().expect("pastes").clone()
    }
}

fn photo() -> IncomingContent {
    IncomingContent::from_bytes(vec![1, 2, 3])
        .with_name("photo.png")
        .with_mime_type("image/png")
}

fn text(value: &str) -> ClipboardData {
    ClipboardData {
        text: Some(value.to_owned()),
        ..ClipboardData::default()
    }
}

#[test]
fn a_pasted_picture_reaches_the_app_and_no_text_field() {
    let copied = ClipboardData {
        items: vec![photo()],
        ..text("photo.png")
    };
    App::after_copying(copied.clone(), |app| {
        app.focus_field();
        assert!(app.press(Key::V, "v"));
        assert_eq!(app.pastes(), [copied]);
        assert_eq!(app.field_text().as_deref(), Some(""));
    });
}

#[test]
fn pasted_text_goes_to_the_focused_field_alone() {
    App::after_copying(text("hello"), |app| {
        app.focus_field();
        assert!(app.press(Key::V, "v"));
        assert_eq!(app.field_text().as_deref(), Some("hello"));
        assert!(app.pastes().is_empty());
    });
}

#[test]
fn text_that_no_field_takes_reaches_the_app() {
    App::after_copying(text("https://example.com"), |app| {
        assert!(app.press(Key::V, "v"));
        assert_eq!(app.pastes(), [text("https://example.com")]);
    });
}

#[test]
fn rich_text_with_a_picture_of_itself_goes_to_the_field() {
    let copied = ClipboardData {
        items: vec![photo()],
        html: Some("<b>bold</b>".to_owned()),
        ..text("bold")
    };
    App::after_copying(copied, |app| {
        app.focus_field();
        assert!(app.press(Key::V, "v"));
        assert_eq!(app.field_text().as_deref(), Some("bold"));
        assert!(app.pastes().is_empty());
    });
}
