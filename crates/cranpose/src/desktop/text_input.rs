use std::{cell::Cell, rc::Rc, sync::Arc};

use cranpose_app_shell::{ImeEditorState, SurfaceMut};
use cranpose_render_common::RenderScene;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{KeyboardCapitalization, KeyboardType, Rect, text_field_focus::ImeCaretGeometry};
use winit::{
    dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize, Position, Size},
    window::{
        ImeCapabilities, ImeEnableRequest, ImeHint, ImePurpose, ImeRequest, ImeRequestData,
        ImeRequestError, Window,
    },
};

const FALLBACK_CARET_HEIGHT: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DesktopImeRect {
    x_bits: u32,
    y_bits: u32,
    width_bits: u32,
    height_bits: u32,
}

impl DesktopImeRect {
    pub(super) fn from_rect(rect: Rect) -> Option<Self> {
        if !(rect.x.is_finite()
            && rect.y.is_finite()
            && rect.width.is_finite()
            && rect.height.is_finite())
        {
            return None;
        }
        Some(Self::from_finite(
            rect.x.max(0.0),
            rect.y.max(0.0),
            rect.width.max(1.0),
            rect.height.max(1.0),
        ))
    }

    pub(super) fn default_fallback() -> Self {
        Self::from_finite(0.0, 0.0, 1.0, FALLBACK_CARET_HEIGHT)
    }

    fn from_finite(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x_bits: x.to_bits(),
            y_bits: y.to_bits(),
            width_bits: width.to_bits(),
            height_bits: height.to_bits(),
        }
    }

    pub(super) fn x(self) -> f32 {
        f32::from_bits(self.x_bits)
    }

    pub(super) fn y(self) -> f32 {
        f32::from_bits(self.y_bits)
    }

    pub(super) fn width(self) -> f32 {
        f32::from_bits(self.width_bits)
    }

    pub(super) fn height(self) -> f32 {
        f32::from_bits(self.height_bits)
    }

    // In pixels: the window's own scale may differ from winit's.
    pub(super) fn to_winit(self, scale: f64) -> (Position, Size) {
        let position: PhysicalPosition<i32> =
            LogicalPosition::new(f64::from(self.x()), f64::from(self.y())).to_physical(scale);
        let size: PhysicalSize<u32> =
            LogicalSize::new(f64::from(self.width()), f64::from(self.height())).to_physical(scale);
        (position.into(), size.into())
    }
}

// The pixels of a window per logical pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WindowScale(u64);

impl WindowScale {
    pub(super) fn new(factor: f64) -> Self {
        Self(factor.to_bits())
    }

    pub(super) fn factor(self) -> f64 {
        f64::from_bits(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DesktopImeState {
    pub(super) cursor_area: DesktopImeRect,
    pub(super) scale: WindowScale,
    pub(super) hint: ImeHint,
    pub(super) purpose: ImePurpose,
}

impl DesktopImeState {
    pub(super) fn fallback(scale: WindowScale) -> Self {
        Self {
            cursor_area: DesktopImeRect::default_fallback(),
            scale,
            hint: ImeHint::NONE,
            purpose: ImePurpose::Normal,
        }
    }

    pub(super) fn to_request_data(self) -> ImeRequestData {
        let (position, size) = self.cursor_area.to_winit(self.scale.factor());
        ImeRequestData::default()
            .with_cursor_area(position, size)
            .with_hint_and_purpose(self.hint, self.purpose)
    }

    pub(super) fn diff_request_data(previous: Option<Self>, next: Self) -> Option<ImeRequestData> {
        if previous == Some(next) {
            return None;
        }
        let mut data = ImeRequestData::default();
        if previous
            .is_none_or(|prev| (prev.cursor_area, prev.scale) != (next.cursor_area, next.scale))
        {
            let (position, size) = next.cursor_area.to_winit(next.scale.factor());
            data = data.with_cursor_area(position, size);
        }
        if previous.is_none_or(|prev| (prev.hint, prev.purpose) != (next.hint, next.purpose)) {
            data = data.with_hint_and_purpose(next.hint, next.purpose);
        }
        Some(data)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldSensitivity {
    Normal,
    Password,
}

impl FieldSensitivity {
    pub(super) const fn from_password_flag(is_password: bool) -> Self {
        if is_password {
            Self::Password
        } else {
            Self::Normal
        }
    }

    pub(super) const fn is_password(self) -> bool {
        matches!(self, Self::Password)
    }
}

pub(super) struct ImeFieldSnapshot<'a> {
    pub(super) editor: &'a ImeEditorState,
    pub(super) caret_geometry: Option<&'a ImeCaretGeometry>,
    pub(super) field_bounds: Option<Rect>,
    pub(super) sensitivity: FieldSensitivity,
    pub(super) scale: WindowScale,
}

pub(super) fn ime_capabilities() -> ImeCapabilities {
    ImeCapabilities::new()
        .with_cursor_area()
        .with_hint_and_purpose()
}

pub(super) fn ime_purpose(
    keyboard_type: KeyboardType,
    sensitivity: FieldSensitivity,
) -> ImePurpose {
    match keyboard_type {
        KeyboardType::Password => ImePurpose::Password,
        KeyboardType::NumberPassword => ImePurpose::Pin,
        KeyboardType::Number | KeyboardType::Decimal => ImePurpose::Number,
        KeyboardType::Phone => ImePurpose::Phone,
        KeyboardType::Uri => ImePurpose::Url,
        KeyboardType::Email => ImePurpose::Email,
        KeyboardType::Text | KeyboardType::Ascii if sensitivity.is_password() => {
            ImePurpose::Password
        }
        KeyboardType::Text | KeyboardType::Ascii => ImePurpose::Normal,
    }
}

pub(super) fn ime_hint(editor: &ImeEditorState, sensitivity: FieldSensitivity) -> ImeHint {
    let mut hint = ImeHint::NONE;
    let options = editor.keyboard_options;
    if sensitivity.is_password() || options.keyboard_type.is_password() {
        hint |= ImeHint::HIDDEN_TEXT | ImeHint::SENSITIVE_DATA;
    } else {
        if options.corrects() {
            hint |= ImeHint::COMPLETION | ImeHint::SPELLCHECK;
        }
        match options.capitalization {
            KeyboardCapitalization::Sentences => hint |= ImeHint::AUTO_CAPITALIZATION,
            KeyboardCapitalization::Characters => hint |= ImeHint::UPPERCASE,
            KeyboardCapitalization::Words => hint |= ImeHint::TITLECASE,
            KeyboardCapitalization::None => {}
        }
        if options.keyboard_type == KeyboardType::Ascii {
            hint |= ImeHint::LATIN;
        }
    }
    if !editor.single_line {
        hint |= ImeHint::MULTILINE;
    }
    hint
}

pub(super) fn ime_cursor_area(snapshot: &ImeFieldSnapshot<'_>) -> DesktopImeRect {
    if let Some(geometry) = snapshot.caret_geometry {
        let (byte_start, byte_end) = snapshot.editor.composition.unwrap_or((
            snapshot.editor.selection_start,
            snapshot.editor.selection_end,
        ));
        let text = snapshot.editor.text.as_str();
        let clamped_start = text.floor_char_boundary(byte_start.min(text.len()));
        let clamped_end = text.floor_char_boundary(byte_end.min(text.len()));
        let char_start = text
            .get(..clamped_start)
            .map_or(0, |prefix| prefix.chars().count());
        let char_end = text
            .get(..clamped_end)
            .map_or(char_start, |prefix| prefix.chars().count());
        let rect = geometry.range_rect(char_start, char_end);
        if let Some(area) = DesktopImeRect::from_rect(rect) {
            return area;
        }
    }
    if let Some(bounds) = snapshot.field_bounds.and_then(DesktopImeRect::from_rect) {
        return bounds;
    }
    DesktopImeRect::default_fallback()
}

pub(super) fn compute_ime_state(snapshot: &ImeFieldSnapshot<'_>) -> DesktopImeState {
    DesktopImeState {
        cursor_area: ime_cursor_area(snapshot),
        scale: snapshot.scale,
        hint: ime_hint(snapshot.editor, snapshot.sensitivity),
        purpose: ime_purpose(
            snapshot.editor.keyboard_options.keyboard_type,
            snapshot.sensitivity,
        ),
    }
}

#[derive(Default)]
pub(super) struct DesktopImeTracker {
    enabled: Cell<bool>,
    dirty: Cell<bool>,
    last_edit_count: Cell<u64>,
    last_layer_moves: Cell<u64>,
    last_sent: Cell<Option<DesktopImeState>>,
}

impl DesktopImeTracker {
    pub(super) fn is_enabled(&self) -> bool {
        self.enabled.get()
    }

    pub(super) fn mark_dirty(&self) {
        if self.enabled.get() {
            self.dirty.set(true);
        }
    }

    pub(super) fn on_enabled(&self, initial: DesktopImeState) {
        self.enabled.set(true);
        self.dirty.set(true);
        self.last_sent.set(Some(initial));
    }

    pub(super) fn on_already_enabled(&self) {
        self.enabled.set(true);
        self.dirty.set(true);
    }

    pub(super) fn on_disabled(&self) {
        self.enabled.set(false);
        self.dirty.set(false);
        self.last_sent.set(None);
    }

    pub(super) fn needs_sync(&self, edit_count: u64, layer_moves: u64) -> bool {
        self.enabled.get()
            && (self.dirty.get()
                || self.last_edit_count.get() != edit_count
                || self.last_layer_moves.get() != layer_moves)
    }

    pub(super) fn mark_clean(&self, edit_count: u64, layer_moves: u64) {
        self.dirty.set(false);
        self.last_edit_count.set(edit_count);
        self.last_layer_moves.set(layer_moves);
    }

    pub(super) fn plan_update(
        &self,
        next: DesktopImeState,
        edit_count: u64,
        layer_moves: u64,
    ) -> Option<ImeRequestData> {
        self.mark_clean(edit_count, layer_moves);
        let previous = self.last_sent.get();
        let diff = DesktopImeState::diff_request_data(previous, next)?;
        self.last_sent.set(Some(next));
        Some(diff)
    }

    pub(super) fn record_sent(&self, state: DesktopImeState) {
        self.last_sent.set(Some(state));
    }
}

pub(super) fn dispatch_ime_event(
    surface: &mut SurfaceMut<'_, WgpuRenderer>,
    ime_event: winit::event::Ime,
) {
    use winit::event::Ime;

    match ime_event {
        Ime::Preedit(text, cursor) => {
            let _: bool = surface.on_ime_preedit(&text, cursor);
        }
        Ime::Commit(text) => {
            let _: bool = surface.on_ime_preedit("", None);
            let _: bool = surface.on_paste(&text);
        }
        Ime::Enabled => {}
        Ime::Disabled => {
            let _: bool = surface.on_ime_preedit("", None);
        }
        Ime::DeleteSurrounding {
            before_bytes,
            after_bytes,
        } => {
            let _: bool = surface.on_ime_delete_surrounding(before_bytes, after_bytes);
        }
    }
}

pub(super) fn sync_surface_ime(
    surface: &mut SurfaceMut<'_, WgpuRenderer>,
    (window, scale): (&dyn Window, WindowScale),
    tracker: &DesktopImeTracker,
) {
    if !tracker.is_enabled() {
        return;
    }
    let edit_count = surface.ime_edit_count();
    let layer_moves = surface.scene().layer_moves();
    if !tracker.needs_sync(edit_count, layer_moves) {
        return;
    }
    let Some(editor) = surface.ime_editor_state() else {
        tracker.mark_clean(edit_count, layer_moves);
        return;
    };
    let caret_geometry = surface.ime_caret_geometry();
    let field_bounds = if caret_geometry.is_none() {
        surface.ime_field_bounds()
    } else {
        None
    };
    let sensitivity = FieldSensitivity::from_password_flag(surface.ime_field_is_password());
    let next = compute_ime_state(&ImeFieldSnapshot {
        editor: &editor,
        caret_geometry: caret_geometry.as_ref(),
        field_bounds,
        sensitivity,
        scale,
    });
    let Some(update_data) = tracker.plan_update(next, edit_count, layer_moves) else {
        return;
    };
    match window.request_ime_update(ImeRequest::Update(update_data)) {
        Ok(()) => {}
        Err(ImeRequestError::NotEnabled) => {
            if let Some(enable) = ImeEnableRequest::new(ime_capabilities(), next.to_request_data())
            {
                match window.request_ime_update(ImeRequest::Enable(enable)) {
                    Ok(()) | Err(ImeRequestError::AlreadyEnabled) => tracker.record_sent(next),
                    Err(error) => log::debug!("winit IME re-enable failed: {error}"),
                }
            }
        }
        Err(error) => log::debug!("winit IME update failed: {error}"),
    }
}

pub(super) struct DesktopTextInput {
    window: std::sync::Weak<dyn Window>,
    tracker: Rc<DesktopImeTracker>,
}

impl DesktopTextInput {
    pub(super) fn install(
        surface: &mut SurfaceMut<'_, WgpuRenderer>,
        window: &Arc<dyn Window>,
    ) -> Rc<DesktopImeTracker> {
        let tracker = Rc::new(DesktopImeTracker::default());
        surface.set_platform_text_input(Rc::new(Self {
            window: Arc::downgrade(window),
            tracker: Rc::clone(&tracker),
        }));
        tracker
    }

    fn initial_state_from_focus() -> DesktopImeState {
        let scale = WindowScale::new(f64::from(cranpose_ui::current_density()));
        let Some(editor) = cranpose_ui::text_field_focus::focused_editor_state() else {
            return DesktopImeState::fallback(scale);
        };
        let caret_geometry = cranpose_ui::text_field_focus::focused_caret_geometry();
        let field_bounds = if caret_geometry.is_none() {
            cranpose_ui::text_field_focus::focused_field_bounds()
        } else {
            None
        };
        let sensitivity = FieldSensitivity::from_password_flag(
            editor.keyboard_options.keyboard_type.is_password(),
        );
        compute_ime_state(&ImeFieldSnapshot {
            editor: &editor,
            caret_geometry: caret_geometry.as_ref(),
            field_bounds,
            sensitivity,
            scale,
        })
    }
}

impl cranpose_app_shell::PlatformTextInputHandler for DesktopTextInput {
    fn show_keyboard(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let initial = Self::initial_state_from_focus();
        let Some(enable) = ImeEnableRequest::new(ime_capabilities(), initial.to_request_data())
        else {
            return;
        };
        match window.request_ime_update(ImeRequest::Enable(enable)) {
            Ok(()) => self.tracker.on_enabled(initial),
            Err(ImeRequestError::AlreadyEnabled) => self.tracker.on_already_enabled(),
            Err(error) => log::debug!("winit IME enable failed: {error}"),
        }
    }

    fn hide_keyboard(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        match window.request_ime_update(ImeRequest::Disable) {
            Ok(()) | Err(ImeRequestError::NotEnabled) => {}
            Err(error) => log::debug!("winit IME disable failed: {error}"),
        }
        self.tracker.on_disabled();
    }
}

#[cfg(test)]
#[path = "tests/text_input_tests.rs"]
mod tests;
