use std::{
    cell::{Cell, RefCell},
    collections::hash_map::Entry,
    rc::Rc,
    sync::Arc,
};

use android_activity::{
    AndroidApp,
    input::{KeyAction, KeyCharacterMap, KeyMapChar, Keycode, MetaState},
};
use cranpose_app_shell::{
    AppShell, ImeEditorState, Key, KeyEvent, KeyEventType, Modifiers, PlatformTextInputHandler,
};
use cranpose_core::collections::map::HashMap;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    PlatformTextMenuHandler, Rect, TextMenuRequest, text_field_focus::ImeCaretGeometry,
};

use super::{
    event_loop::set_android_ime_bottom_px,
    text_input::{
        AndroidImeEvent, AndroidImeEventQueue, hide_android_text_action_menu,
        hide_android_text_input, ime_action_from_android, place_android_text_input,
        read_android_clipboard_text, show_android_text_action_menu, show_android_text_input,
        update_android_cursor_anchor, update_android_text_input_state,
        write_android_clipboard_text,
    },
    text_input_wire::{
        AndroidActionMenuOptions, AndroidTextAction, CursorAnchorSnapshot,
        commit_cursor_byte_offset, cursor_anchor_from_geometry,
        delete_surrounding_code_points_bytes, physical_ltrb_rect, resolve_composing_cursor_bytes,
        utf16_offset,
    },
};

pub(super) fn install_text_hooks(
    shell: &mut AppShell<WgpuRenderer>,
    session: &Rc<AndroidImeSession>,
    android_platform: &cranpose_platform_android::AndroidPlatform,
) {
    session.surface_transform.set((
        android_platform.scale_factor(),
        android_platform.input_surface_offset_px(),
    ));
    shell.set_platform_text_input(Rc::new(AndroidSoftKeyboard::new(Rc::clone(session))));
    shell.set_platform_text_menu(AndroidTextMenu {
        session: Rc::clone(session),
    });
}

const ANDROID_KEY_ACTION_DOWN: i32 = 0;
const ANDROID_KEY_ACTION_UP: i32 = 1;

pub(crate) struct AndroidImeSession {
    app: AndroidApp,
    queue: Arc<AndroidImeEventQueue>,
    active: Cell<bool>,
    bridge_failed: Cell<bool>,
    last_synced: RefCell<Option<ImeEditorState>>,
    /// The field bounds last sent to the editor view; `None` after the
    /// editor shows, so it is placed again.
    last_placed: Cell<Option<[i32; 4]>>,
    // The cursor anchor snapshot last pushed to Java; deduplicated so
    // unchanged frames cost zero JNI calls.
    last_cursor_anchor: Cell<Option<CursorAnchorSnapshot>>,
    pub(super) surface_transform: Cell<(f32, (f64, f64))>,
    menu_visible: Cell<bool>,
}

impl AndroidImeSession {
    pub(crate) fn new(app: AndroidApp, queue: Arc<AndroidImeEventQueue>) -> Rc<Self> {
        Rc::new(Self {
            app,
            queue,
            active: Cell::new(false),
            bridge_failed: Cell::new(false),
            last_synced: RefCell::new(None),
            last_placed: Cell::new(None),
            last_cursor_anchor: Cell::new(None),
            surface_transform: Cell::new((1.0, (0.0, 0.0))),
            menu_visible: Cell::new(false),
        })
    }

    pub(crate) fn app(&self) -> &AndroidApp {
        &self.app
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active.get() && !self.bridge_failed.get()
    }

    pub(crate) fn sync_editor_state(&self, state: Option<ImeEditorState>) {
        if !self.is_active() {
            return;
        }
        let Some(state) = state else {
            return;
        };
        if self.last_synced.borrow().as_ref() == Some(&state) {
            return;
        }
        // The keyboard reads its options when its session starts, so a
        // change of them starts it again.
        let keyboard_changed = self.last_synced.borrow().as_ref().is_some_and(|last| {
            last.keyboard_options != state.keyboard_options || last.single_line != state.single_line
        });
        let synced = if keyboard_changed {
            self.last_placed.set(None);
            self.last_cursor_anchor.set(None);
            show_android_text_input(&self.app, &self.queue, &state)
        } else {
            update_android_text_input_state(&self.app, &state)
        };
        match synced {
            Ok(()) => {
                *self.last_synced.borrow_mut() = Some(state);
            }
            Err(error) => {
                log::warn!("Android IME state sync failed: {error}");
            }
        }
    }

    /// Moves the editor view over the focused field when its physical
    /// `bounds` changed.
    pub(crate) fn sync_field_bounds(&self, bounds: Option<[i32; 4]>) {
        let Some(bounds) = bounds.filter(|_| self.is_active()) else {
            return;
        };
        if self.last_placed.get() == Some(bounds) {
            return;
        }
        match place_android_text_input(&self.app, bounds) {
            Ok(()) => self.last_placed.set(Some(bounds)),
            Err(error) => log::warn!("Android IME editor placement failed: {error}"),
        }
    }

    // Syncs editor state, field bounds, and CursorAnchorInfo with the shell.
    pub(crate) fn sync_with_shell(
        &self,
        shell: &mut AppShell<WgpuRenderer>,
        android_platform: &cranpose_platform_android::AndroidPlatform,
    ) {
        let scale = android_platform.scale_factor();
        let offset_px = android_platform.input_surface_offset_px();
        self.surface_transform.set((scale, offset_px));
        let editor_state = shell.ime_editor_state();
        self.sync_editor_state(editor_state.clone());
        let field_bounds = shell.ime_field_bounds();
        self.sync_field_bounds(field_bounds.map(|bounds| android_platform.physical_rect(bounds)));
        let geometry = shell.ime_caret_geometry();
        self.sync_cursor_anchor(
            editor_state.as_ref(),
            geometry.as_ref(),
            field_bounds,
            scale,
            offset_px,
        );
    }

    // Pushes live caret and composing-region geometry for `CursorAnchorInfo`
    // only when it changed since the last frame.
    pub(crate) fn sync_cursor_anchor(
        &self,
        state: Option<&ImeEditorState>,
        geometry: Option<&ImeCaretGeometry>,
        field_bounds: Option<Rect>,
        scale: f32,
        offset_px: (f64, f64),
    ) {
        if !self.is_active() {
            return;
        }
        let Some(state) = state else {
            return;
        };
        let Some(snapshot) =
            cursor_anchor_from_geometry(state, geometry, field_bounds, scale, offset_px)
        else {
            return;
        };
        if self.last_cursor_anchor.get() == Some(snapshot) {
            return;
        }
        match update_android_cursor_anchor(&self.app, snapshot) {
            Ok(()) => self.last_cursor_anchor.set(Some(snapshot)),
            Err(error) => log::warn!("Android IME cursor anchor sync failed: {error}"),
        }
    }

    fn show(&self) {
        if self.bridge_failed.get() {
            self.show_soft_input_only();
            return;
        }
        self.last_placed.set(None);
        self.last_cursor_anchor.set(None);
        self.menu_visible.set(false);

        let state = cranpose_ui::text_field_focus::focused_editor_state().unwrap_or_else(|| {
            ImeEditorState {
                text: String::new(),
                selection_start: 0,
                selection_end: 0,
                composition: None,
                single_line: true,
                keyboard_options: cranpose_ui::KeyboardOptions::default(),
            }
        });

        match show_android_text_input(&self.app, &self.queue, &state) {
            Ok(()) => {
                self.active.set(true);
                *self.last_synced.borrow_mut() = Some(state);
            }
            Err(error) => {
                log::warn!(
                    "Android IME editor bridge unavailable, falling back to key-event input \
                     (include cranpose/android/java sources for full IME support): {error}"
                );
                self.bridge_failed.set(true);
                self.show_soft_input_only();
            }
        }
    }

    fn hide(&self) {
        if self.bridge_failed.get() {
            self.app.hide_soft_input(false);
            return;
        }
        self.active.set(false);
        *self.last_synced.borrow_mut() = None;
        self.last_placed.set(None);
        self.last_cursor_anchor.set(None);
        self.menu_visible.set(false);
        if let Err(error) = hide_android_text_input(&self.app) {
            log::warn!("Android IME editor hide failed: {error}");
            self.app.hide_soft_input(false);
        }
    }

    fn show_soft_input_only(&self) {
        self.app.show_soft_input(true);
    }

    pub(crate) fn ensure_hidden(&self) {
        if !self.bridge_failed.get() && self.active.get() {
            self.hide();
        } else {
            self.app.hide_soft_input(false);
        }
    }
}

pub(crate) struct AndroidSoftKeyboard {
    session: Rc<AndroidImeSession>,
}

impl AndroidSoftKeyboard {
    pub(crate) fn new(session: Rc<AndroidImeSession>) -> Self {
        Self { session }
    }
}

impl PlatformTextInputHandler for AndroidSoftKeyboard {
    fn show_keyboard(&self) {
        self.session.show();
    }

    fn hide_keyboard(&self) {
        self.session.hide();
    }
}

pub(crate) struct AndroidTextMenu {
    pub(crate) session: Rc<AndroidImeSession>,
}

impl PlatformTextMenuHandler for AndroidTextMenu {
    fn present_text_menu(&self, request: TextMenuRequest) -> bool {
        if !self.session.is_active() {
            return false;
        }
        let (scale, offset_px) = self.session.surface_transform.get();
        let Some(bounds) = physical_ltrb_rect(request.anchor_rect, scale, offset_px) else {
            return false;
        };
        let Some(options) = AndroidActionMenuOptions::from_request(bounds, &request) else {
            return false;
        };
        match show_android_text_action_menu(self.session.app(), &options) {
            Ok(()) => {
                self.session.menu_visible.set(true);
                true
            }
            Err(error) => {
                log::warn!("Android floating ActionMode failed: {error}");
                false
            }
        }
    }

    fn dismiss_text_menu(&self) {
        if !self.session.menu_visible.replace(false) {
            return;
        }
        if let Err(error) = hide_android_text_action_menu(self.session.app()) {
            log::warn!("Android floating ActionMode dismiss failed: {error}");
        }
    }
}

pub(crate) fn ime_key_event(
    action: i32,
    key_code: i32,
    meta_state: i32,
    unicode_char: i32,
) -> Option<KeyEvent> {
    let event_type = match action {
        ANDROID_KEY_ACTION_DOWN => KeyEventType::KeyDown,
        ANDROID_KEY_ACTION_UP => KeyEventType::KeyUp,
        _ => return None,
    };

    let key = map_keycode(Keycode::from(key_code.max(0) as u32));
    let modifiers = map_modifiers(MetaState(meta_state.max(0) as u32));

    let text = if event_type == KeyEventType::KeyDown {
        u32::try_from(unicode_char)
            .ok()
            .and_then(char::from_u32)
            .filter(|ch| *ch != '\0' && !ch.is_control())
            .map_or_default(|ch| ch.to_string())
    } else {
        String::new()
    };

    if key == Key::Unknown && text.is_empty() {
        return None;
    }

    Some(KeyEvent::new(key, text, modifiers, event_type))
}

pub(crate) struct AndroidKeyTranslator {
    app: AndroidApp,
    key_maps: HashMap<i32, Option<KeyCharacterMap>>,
    combining_accent: Option<char>,
}

impl AndroidKeyTranslator {
    pub(crate) fn new(app: AndroidApp) -> Self {
        Self {
            app,
            key_maps: HashMap::default(),
            combining_accent: None,
        }
    }

    pub(crate) fn translate(
        &mut self,
        event: &android_activity::input::KeyEvent<'_>,
    ) -> Option<KeyEvent> {
        let event_type = match event.action() {
            KeyAction::Down => KeyEventType::KeyDown,
            KeyAction::Up => KeyEventType::KeyUp,
            _ => return None,
        };

        let key = map_keycode(event.key_code());
        let modifiers = map_modifiers(event.meta_state());

        let text = if event_type == KeyEventType::KeyDown {
            self.key_character(event)
        } else {
            String::new()
        };

        if key == Key::Unknown && text.is_empty() {
            return None;
        }

        let repeat_count = u32::try_from(event.repeat_count()).unwrap_or(0);
        Some(KeyEvent::new(key, text, modifiers, event_type).with_repeat_count(repeat_count))
    }

    fn key_character(&mut self, event: &android_activity::input::KeyEvent<'_>) -> String {
        let device_id = event.device_id();
        let key_map = match self.key_maps.entry(device_id) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let map = self
                    .app
                    .device_key_character_map(device_id)
                    .map_err(|error| {
                        log::warn!("No key character map for input device {device_id}: {error}");
                    })
                    .ok();
                entry.insert(map)
            }
        };
        let Some(key_map) = key_map.as_ref() else {
            return String::new();
        };

        match key_map.get(event.key_code(), event.meta_state()) {
            Ok(KeyMapChar::Unicode(ch)) => {
                let ch = match self.combining_accent.take() {
                    Some(accent) => match key_map.get_dead_char(accent, ch) {
                        Ok(Some(combined)) => combined,
                        Ok(None) => ch,
                        Err(error) => {
                            log::warn!("KeyCharacterMap::get_dead_char failed: {error}");
                            ch
                        }
                    },
                    None => ch,
                };
                if ch.is_control() {
                    String::new()
                } else {
                    ch.to_string()
                }
            }
            Ok(KeyMapChar::CombiningAccent(accent)) => {
                self.combining_accent = Some(accent);
                String::new()
            }
            Ok(KeyMapChar::None) => String::new(),
            Err(error) => {
                log::warn!("KeyCharacterMap::get failed: {error}");
                String::new()
            }
        }
    }
}

fn map_modifiers(meta_state: MetaState) -> Modifiers {
    Modifiers {
        shift: meta_state.shift_on(),
        ctrl: meta_state.ctrl_on(),
        alt: meta_state.alt_on(),
        meta: meta_state.meta_on(),
    }
}

const ANDROID_KEYS: [(Keycode, Key); 111] = [
    (Keycode::A, Key::A),
    (Keycode::B, Key::B),
    (Keycode::C, Key::C),
    (Keycode::D, Key::D),
    (Keycode::E, Key::E),
    (Keycode::F, Key::F),
    (Keycode::G, Key::G),
    (Keycode::H, Key::H),
    (Keycode::I, Key::I),
    (Keycode::J, Key::J),
    (Keycode::K, Key::K),
    (Keycode::L, Key::L),
    (Keycode::M, Key::M),
    (Keycode::N, Key::N),
    (Keycode::O, Key::O),
    (Keycode::P, Key::P),
    (Keycode::Q, Key::Q),
    (Keycode::R, Key::R),
    (Keycode::S, Key::S),
    (Keycode::T, Key::T),
    (Keycode::U, Key::U),
    (Keycode::V, Key::V),
    (Keycode::W, Key::W),
    (Keycode::X, Key::X),
    (Keycode::Y, Key::Y),
    (Keycode::Z, Key::Z),
    (Keycode::Keycode0, Key::Zero),
    (Keycode::Keycode1, Key::One),
    (Keycode::Keycode2, Key::Two),
    (Keycode::Keycode3, Key::Three),
    (Keycode::Keycode4, Key::Four),
    (Keycode::Keycode5, Key::Five),
    (Keycode::Keycode6, Key::Six),
    (Keycode::Keycode7, Key::Seven),
    (Keycode::Keycode8, Key::Eight),
    (Keycode::Keycode9, Key::Nine),
    (Keycode::F1, Key::F1),
    (Keycode::F2, Key::F2),
    (Keycode::F3, Key::F3),
    (Keycode::F4, Key::F4),
    (Keycode::F5, Key::F5),
    (Keycode::F6, Key::F6),
    (Keycode::F7, Key::F7),
    (Keycode::F8, Key::F8),
    (Keycode::F9, Key::F9),
    (Keycode::F10, Key::F10),
    (Keycode::F11, Key::F11),
    (Keycode::F12, Key::F12),
    (Keycode::Sysrq, Key::PrintScreen),
    (Keycode::Del, Key::Backspace),
    (Keycode::ForwardDel, Key::Delete),
    (Keycode::Enter, Key::Enter),
    (Keycode::NumpadEnter, Key::NumPadEnter),
    (Keycode::Tab, Key::Tab),
    (Keycode::Space, Key::Spacebar),
    (Keycode::Escape, Key::Escape),
    (Keycode::ShiftLeft, Key::ShiftLeft),
    (Keycode::ShiftRight, Key::ShiftRight),
    (Keycode::CtrlLeft, Key::CtrlLeft),
    (Keycode::CtrlRight, Key::CtrlRight),
    (Keycode::AltLeft, Key::AltLeft),
    (Keycode::AltRight, Key::AltRight),
    (Keycode::MetaLeft, Key::MetaLeft),
    (Keycode::MetaRight, Key::MetaRight),
    (Keycode::Minus, Key::Minus),
    (Keycode::Equals, Key::Equals),
    (Keycode::LeftBracket, Key::LeftBracket),
    (Keycode::RightBracket, Key::RightBracket),
    (Keycode::Backslash, Key::Backslash),
    (Keycode::Semicolon, Key::Semicolon),
    (Keycode::Apostrophe, Key::Apostrophe),
    (Keycode::Comma, Key::Comma),
    (Keycode::Period, Key::Period),
    (Keycode::Slash, Key::Slash),
    (Keycode::Grave, Key::Grave),
    (Keycode::DpadUp, Key::DirectionUp),
    (Keycode::DpadDown, Key::DirectionDown),
    (Keycode::DpadLeft, Key::DirectionLeft),
    (Keycode::DpadRight, Key::DirectionRight),
    (Keycode::DpadCenter, Key::DirectionCenter),
    (Keycode::MoveHome, Key::MoveHome),
    (Keycode::MoveEnd, Key::MoveEnd),
    (Keycode::PageUp, Key::PageUp),
    (Keycode::PageDown, Key::PageDown),
    (Keycode::Back, Key::Back),
    (Keycode::Menu, Key::Menu),
    (Keycode::Search, Key::Search),
    (Keycode::Info, Key::Info),
    (Keycode::Guide, Key::Guide),
    (Keycode::Settings, Key::Settings),
    (Keycode::ChannelUp, Key::ChannelUp),
    (Keycode::ChannelDown, Key::ChannelDown),
    (Keycode::ProgRed, Key::ProgramRed),
    (Keycode::ProgGreen, Key::ProgramGreen),
    (Keycode::ProgYellow, Key::ProgramYellow),
    (Keycode::ProgBlue, Key::ProgramBlue),
    (Keycode::MediaPlay, Key::MediaPlay),
    (Keycode::MediaPause, Key::MediaPause),
    (Keycode::MediaPlayPause, Key::MediaPlayPause),
    (Keycode::MediaStop, Key::MediaStop),
    (Keycode::MediaNext, Key::MediaNext),
    (Keycode::MediaPrevious, Key::MediaPrevious),
    (Keycode::MediaRewind, Key::MediaRewind),
    (Keycode::MediaFastForward, Key::MediaFastForward),
    (Keycode::MediaRecord, Key::MediaRecord),
    (Keycode::ButtonA, Key::ButtonA),
    (Keycode::ButtonB, Key::ButtonB),
    (Keycode::ButtonX, Key::ButtonX),
    (Keycode::ButtonY, Key::ButtonY),
    (Keycode::ButtonSelect, Key::ButtonSelect),
    (Keycode::ButtonStart, Key::ButtonStart),
];

fn map_keycode(keycode: Keycode) -> Key {
    ANDROID_KEYS
        .iter()
        .find(|(code, _)| *code == keycode)
        .map_or(Key::Unknown, |(_, key)| *key)
}

fn dispatch_commit_text(shell: &mut AppShell<WgpuRenderer>, text: &str, new_cursor_position: i32) {
    let before = shell.ime_editor_state();
    shell.on_ime_preedit("", None);
    let _ = shell.on_paste(text);
    if new_cursor_position != 1
        && let Some(after) = shell.ime_editor_state()
    {
        let byte =
            commit_cursor_byte_offset(before.as_ref(), text, &after.text, new_cursor_position);
        let _ = shell.on_ime_set_selection(byte, byte);
    }
}

fn dispatch_set_composing_text(
    shell: &mut AppShell<WgpuRenderer>,
    text: &str,
    new_cursor_position: i32,
) {
    let resolved = shell.ime_editor_state().map(|state| {
        let len = state.text.len();
        let (s, e) = state.composition.unwrap_or_else(|| {
            (
                state.selection_start.min(state.selection_end),
                state.selection_start.max(state.selection_end),
            )
        });
        let start = state.text.floor_char_boundary(s.min(e).min(len));
        let end = state.text.floor_char_boundary(s.max(e).min(len));
        resolve_composing_cursor_bytes(
            &state.text[..start],
            text,
            &state.text[end..],
            new_cursor_position,
        )
    });
    let (cursor_bytes, doc_bytes) = resolved.unwrap_or((
        if new_cursor_position > 0 {
            text.len()
        } else {
            0
        },
        0,
    ));
    shell.on_ime_preedit(text, Some((cursor_bytes, cursor_bytes)));
    if resolved.is_some()
        && let Some(after) = shell.ime_editor_state()
        && after.selection_start != doc_bytes
    {
        let _ = shell.on_ime_set_selection(doc_bytes, doc_bytes);
    }
}

fn dispatch_delete_surrounding_code_points(
    shell: &mut AppShell<WgpuRenderer>,
    before_code_points: usize,
    after_code_points: usize,
) {
    let Some(state) = shell.ime_editor_state() else {
        return;
    };
    let sel_start = usize::try_from(utf16_offset(&state.text, state.selection_start)).unwrap_or(0);
    let sel_end = usize::try_from(utf16_offset(&state.text, state.selection_end)).unwrap_or(0);
    let (before_bytes, after_bytes) = delete_surrounding_code_points_bytes(
        &state.text,
        sel_start,
        sel_end,
        before_code_points,
        after_code_points,
    );
    let _ = shell.on_ime_delete_surrounding(before_bytes, after_bytes);
}

fn dispatch_text_action(
    app: &AndroidApp,
    shell: &mut AppShell<WgpuRenderer>,
    action: AndroidTextAction,
) {
    if matches!(
        action,
        AndroidTextAction::Cut | AndroidTextAction::Paste | AndroidTextAction::SelectAll
    ) {
        let _ = shell.on_ime_finish_composing();
    }
    let has_clipboard = shell
        .app_context()
        .enter(cranpose_ui::clipboard_session::has_platform_clipboard);
    if has_clipboard || action == AndroidTextAction::SelectAll {
        let _ = shell.on_text_menu_action(action.into_menu_action());
        return;
    }
    match action {
        AndroidTextAction::Cut => {
            if let Some(text) = shell.on_cut() {
                write_android_clipboard_text(app, &text);
            }
        }
        AndroidTextAction::Copy => {
            if let Some(text) = shell.on_copy() {
                write_android_clipboard_text(app, &text);
            }
        }
        AndroidTextAction::Paste => {
            if let Some(text) = read_android_clipboard_text(app) {
                let _ = shell.on_paste(&text);
            }
        }
        AndroidTextAction::SelectAll => {}
    }
}

pub(super) fn dispatch_android_ime_event(
    app: &AndroidApp,
    shell: &mut AppShell<WgpuRenderer>,
    event: AndroidImeEvent,
) {
    match event {
        AndroidImeEvent::CommitText {
            text,
            new_cursor_position,
        } => dispatch_commit_text(shell, &text, new_cursor_position),
        AndroidImeEvent::SetComposingText {
            text,
            new_cursor_position,
        } => dispatch_set_composing_text(shell, &text, new_cursor_position),
        AndroidImeEvent::SetComposingRegion {
            start_bytes,
            end_bytes,
        } => {
            let _ = shell.on_ime_set_composing_region(start_bytes, end_bytes);
        }
        AndroidImeEvent::SetSelection {
            start_bytes,
            end_bytes,
        } => {
            let _ = shell.on_ime_set_selection(start_bytes, end_bytes);
        }
        AndroidImeEvent::FinishComposing => {
            let _ = shell.on_ime_finish_composing();
        }
        AndroidImeEvent::DeleteSurrounding {
            before_bytes,
            after_bytes,
        } => {
            let _ = shell.on_ime_delete_surrounding(before_bytes, after_bytes);
        }
        AndroidImeEvent::DeleteSurroundingCodePoints {
            before_code_points,
            after_code_points,
        } => dispatch_delete_surrounding_code_points(shell, before_code_points, after_code_points),
        AndroidImeEvent::Key {
            action,
            key_code,
            meta_state,
            unicode_char,
        } => {
            if let Some(event) = ime_key_event(action, key_code, meta_state, unicode_char) {
                let _ = shell.on_key_event(&event);
            }
        }
        AndroidImeEvent::EditorAction { action } => {
            let _ = shell.on_ime_action(ime_action_from_android(action));
        }
        AndroidImeEvent::TextAction { action } => dispatch_text_action(app, shell, action),
        AndroidImeEvent::ImeInsetsChanged { bottom_px } => set_android_ime_bottom_px(bottom_px),
    }
}
