//! What the text field tests share: a software keyboard that records what
//! the framework asks of it, a shell around a field, and a focused field.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::AppShell;
use cranpose_core::{location_key, remember};
use cranpose_testing::{
    placed_semantics_from_shell,
    robot::{RobotTestRule, TestRenderer},
};
use cranpose_ui::{
    BasicTextFieldOptions, BasicTextFieldWithOptions, FocusRequester, Key, KeyEvent, Modifier,
    Modifiers, PlatformTextInputHandler, PlatformTextMenuHandler, Rect, TextFieldState,
    TextMenuRequest,
    text_selection::{HANDLE_GRAB_SLOP, HANDLE_RADIUS},
};

pub(crate) const SHIFT: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::NONE
};

/// The platform's command key: Cmd on Apple platforms, Ctrl elsewhere.
pub(crate) const COMMAND: Modifiers = if cfg!(target_vendor = "apple") {
    Modifiers {
        meta: true,
        ..Modifiers::NONE
    }
} else {
    Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    }
};

#[derive(Default)]
pub(crate) struct RecordingKeyboard {
    pub(crate) calls: RefCell<Vec<&'static str>>,
}

impl PlatformTextInputHandler for RecordingKeyboard {
    fn show_keyboard(&self) {
        self.calls.borrow_mut().push("show");
    }

    fn hide_keyboard(&self) {
        self.calls.borrow_mut().push("hide");
    }
}

/// A system's text menu that records what the framework asks of it.
#[derive(Clone, Default)]
pub(crate) struct RecordingMenuHandler {
    /// Whether the system has a menu for the text.
    pub(crate) offers: Rc<Cell<bool>>,
    pub(crate) requests: Rc<RefCell<Vec<TextMenuRequest>>>,
    pub(crate) dismissals: Rc<Cell<u32>>,
}

impl RecordingMenuHandler {
    pub(crate) fn offering() -> Self {
        Self {
            offers: Rc::new(Cell::new(true)),
            requests: Rc::new(RefCell::new(Vec::new())),
            dismissals: Rc::new(Cell::new(0)),
        }
    }
}

impl PlatformTextMenuHandler for RecordingMenuHandler {
    fn offers_text_menu(&self, _request: TextMenuRequest) -> bool {
        self.offers.get()
    }

    fn present_text_menu(&self, request: TextMenuRequest) {
        self.requests.borrow_mut().push(request);
    }

    fn dismiss_text_menu(&self) {
        self.dismissals.set(self.dismissals.get() + 1);
    }
}

/// A 320 × 200 shell around `content`, with a recording keyboard installed
/// and a first frame composed.
#[track_caller]
pub(crate) fn shell_with_keyboard(
    content: impl FnMut() + 'static,
) -> (AppShell<TestRenderer>, Rc<RecordingKeyboard>) {
    let caller = std::panic::Location::caller();
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(caller.file(), caller.line(), caller.column()),
        content,
    );
    shell.set_viewport(320.0, 200.0);
    shell.set_buffer_size(320, 200);
    let keyboard = Rc::new(RecordingKeyboard::default());
    shell.set_platform_text_input(Rc::<RecordingKeyboard>::clone(&keyboard));
    shell.update();
    (shell, keyboard)
}

// The width of `text` in the default style, measured where `shell` measures.
pub(crate) fn text_width(shell: &AppShell<TestRenderer>, text: &str) -> f32 {
    shell.app_context().enter(|| {
        cranpose_ui::text::measure_text(
            &cranpose_ui::text::AnnotatedString::from(text),
            &cranpose_ui::TextStyle::default(),
        )
        .width
    })
}

/// One focused text field in a shell, driven through the shell's key and
/// IME entry points.
pub(crate) struct FocusedField {
    pub(crate) shell: AppShell<TestRenderer>,
    state: Rc<Cell<Option<TextFieldState>>>,
}

impl FocusedField {
    /// A focused field holding `text`, with `options` and the caret at its
    /// end.
    #[track_caller]
    pub(crate) fn new(text: &'static str, options: BasicTextFieldOptions) -> Self {
        Self::composed(text, move |state, modifier| {
            BasicTextFieldWithOptions(state, modifier, options.clone());
        })
    }

    /// A focused field that `field` composes from its state and modifier,
    /// holding `text` with the caret at its end.
    #[track_caller]
    pub(crate) fn composed(
        text: &'static str,
        field: impl Fn(TextFieldState, Modifier) + 'static,
    ) -> Self {
        let requester = FocusRequester::new();
        let state = Rc::new(Cell::new(None));
        let (content_requester, content_state) = (requester.clone(), Rc::clone(&state));
        let (shell, _keyboard) = shell_with_keyboard(move || {
            let text_state = remember(|| TextFieldState::new(text)).with(|state| *state);
            content_state.set(Some(text_state));
            field(
                text_state,
                Modifier::empty()
                    .width(300.0)
                    .height(80.0)
                    .focus_requester(&content_requester),
            );
        });
        requester.request_focus().expect("field focus");
        let mut field = Self { shell, state };
        field.press(Key::MoveEnd, Modifiers::NONE);
        field
    }

    /// The field's state, for edits the app makes.
    pub(crate) fn state(&self) -> TextFieldState {
        self.state.get().expect("composed field")
    }

    pub(crate) fn press(&mut self, key: Key, modifiers: Modifiers) -> &mut Self {
        assert!(
            self.shell
                .on_key_event(&KeyEvent::key_down_with_modifiers(key, "", modifiers)),
            "the focused field takes {key:?}"
        );
        self
    }

    /// Types `text` one key at a time.
    pub(crate) fn type_text(&mut self, text: &str) -> &mut Self {
        for character in text.chars() {
            self.shell
                .on_key_event(&KeyEvent::key_down(Key::Unknown, character.to_string()));
        }
        self
    }

    pub(crate) fn text(&mut self) -> String {
        self.shell.ime_editor_state().expect("focused field").text
    }

    /// The text the field shows, after the next frame lays it out.
    pub(crate) fn shown_text(&mut self) -> String {
        self.shell.update();
        self.shell.with_layout_tree(|tree| {
            fn find(node: &cranpose_ui::LayoutBox) -> Option<String> {
                node.node_data
                    .modifier_slices()
                    .text_content()
                    .map(|text| text.to_string())
                    .or_else(|| node.children.iter().find_map(find))
            }
            tree.and_then(|tree| find(tree.root())).unwrap_or_default()
        })
    }

    /// Taps the field just after `shown_prefix`, the start of what it shows.
    pub(crate) fn tap_after(&mut self, shown_prefix: &str) -> &mut Self {
        let x = text_width(&self.shell, shown_prefix);
        self.tap_at(x)
    }

    // Taps the field `x` from its left edge.
    pub(crate) fn tap_at(&mut self, x: f32) -> &mut Self {
        assert!(self.shell.set_cursor(x, 10.0));
        assert!(self.shell.pointer_pressed());
        assert!(self.shell.pointer_released());
        self
    }

    /// The selection's start and end, lower first.
    pub(crate) fn selection(&mut self) -> (usize, usize) {
        let editor = self.shell.ime_editor_state().expect("focused field");
        (editor.selection_start, editor.selection_end)
    }
}

// The control of a drawn text menu that opens the system's menu.
pub(crate) fn system_menu_control(robot: &mut RobotTestRule<TestRenderer>) -> Option<Rect> {
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_motion();
    let placed = placed_semantics_from_shell(robot.shell_mut())?;
    let control = placed
        .controls()
        .into_iter()
        .find(|node| node.label.as_deref() == Some("System menu"))?;
    Some(control.target_bounds())
}

// Taps the three dots of the drawn text menu.
#[track_caller]
pub(crate) fn open_system_menu(robot: &mut RobotTestRule<TestRenderer>) {
    let control = system_menu_control(robot).expect("the control of the system's menu");
    robot.click_at(
        control.x + control.width * 0.5,
        control.y + control.height * 0.5,
    );
    robot.wait_for_motion();
}

// Returns the hit rect of an on-screen lower selection handle below `min_y`.
pub(crate) fn find_end_selection_handle(
    robot: &mut RobotTestRule<TestRenderer>,
    min_y: f32,
) -> Option<Rect> {
    let handle_width = 2.0 * (HANDLE_RADIUS + HANDLE_GRAB_SLOP);
    robot
        .shell_mut()
        .scene()
        .hit_targets()
        .iter()
        .rev()
        .map(|target| target.rect)
        .find(|rect| {
            (rect.width - handle_width).abs() < 1.0 && rect.height > 48.0 && rect.y >= min_y
        })
}
