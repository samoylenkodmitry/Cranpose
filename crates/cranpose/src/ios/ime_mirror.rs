use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

use cranpose_foundation::text::previous_grapheme_boundary;
use cranpose_ui::{
    ImeAction, ImeEditorState, KeyEvent, KeyboardOptions, Point, Rect, TextMenuAction,
    TextMenuMutability, TextMenuRequest, text_field_focus::ImeCaretGeometry,
};

pub(crate) enum ImeOp {
    Replace(usize, usize, String),
    SetComposition(String, Option<(usize, usize)>),
    FinishComposition,
    SetSelection(usize, usize),
    MenuAction(TextMenuAction),
    // The return key, where it runs the field's keyboard action.
    Action,
    Key(KeyEvent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DelegateChange {
    Text,
    Selection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MirrorSyncResult {
    pub(crate) notify_delegate: Option<DelegateChange>,
    pub(crate) reload_keyboard: bool,
}

#[derive(Default)]
pub(crate) struct ImeMirrorState {
    pub(crate) text: String,
    pub(crate) sel: (usize, usize),
    pub(crate) marked: Option<(usize, usize)>,
    pub(crate) keyboard: KeyboardOptions,
    pub(crate) single_line: bool,
}

impl ImeMirrorState {
    // Whether the return key runs the field's action rather than adding a line.
    pub(crate) fn return_runs_action(&self) -> bool {
        self.single_line || self.keyboard.ime_action.resolve(false) != ImeAction::None
    }

    pub(crate) fn ordered_sel(&self) -> (usize, usize) {
        ordered_range(self.sel.0, self.sel.1, self.text.len())
    }

    pub(crate) fn sync(&mut self, state: ImeEditorState) -> MirrorSyncResult {
        let len = state.text.len();
        let sel = (state.selection_start.min(len), state.selection_end.min(len));
        let marked = state
            .composition
            .map(|(s, e)| ordered_range(s, e, len))
            .filter(|(s, e)| s < e);
        let text_changed = self.text != state.text;
        let selection_changed = self.sel != sel;
        let marked_changed = self.marked != marked;
        let keyboard_changed =
            self.keyboard != state.keyboard_options || self.single_line != state.single_line;
        self.text = state.text;
        self.sel = sel;
        self.marked = marked;
        self.keyboard = state.keyboard_options;
        self.single_line = state.single_line;
        let notify_delegate = if text_changed || marked_changed {
            Some(DelegateChange::Text)
        } else if selection_changed {
            Some(DelegateChange::Selection)
        } else {
            None
        };
        MirrorSyncResult {
            notify_delegate,
            reload_keyboard: keyboard_changed,
        }
    }

    pub(crate) fn apply_replace(&mut self, start: usize, end: usize, text: &str) -> Option<ImeOp> {
        let (start, end) = ordered_range(start, end, self.text.len());
        if !self.text.is_char_boundary(start) || !self.text.is_char_boundary(end) {
            return None;
        }
        self.text.replace_range(start..end, text);
        let caret = start + text.len();
        self.sel = (caret, caret);
        self.marked = None;
        Some(ImeOp::Replace(start, end, text.to_owned()))
    }

    pub(crate) fn insert_text(&mut self, text: &str) -> Option<ImeOp> {
        if text == "\n" && self.return_runs_action() {
            self.marked = None;
            return Some(ImeOp::Action);
        }
        let (start, end) = self.marked.unwrap_or(self.sel);
        self.apply_replace(start, end, text)
    }

    pub(crate) fn delete_backward(&mut self) -> Option<ImeOp> {
        let (start, end) = if self.sel.0 != self.sel.1 {
            self.ordered_sel()
        } else {
            let pos = self.sel.0.min(self.text.len());
            (previous_grapheme_boundary(&self.text, pos), pos)
        };
        if start < end {
            self.apply_replace(start, end, "")
        } else {
            None
        }
    }

    pub(crate) fn set_marked_text(
        &mut self,
        marked_text: &str,
        selected_location_utf16: usize,
        selected_length_utf16: usize,
        not_found_sentinel: usize,
    ) -> Option<ImeOp> {
        if marked_text.is_empty() {
            if let Some((ms, me)) = self.marked.take() {
                let (ms, me) = ordered_range(ms, me, self.text.len());
                if self.text.is_char_boundary(ms) && self.text.is_char_boundary(me) {
                    self.text.replace_range(ms..me, "");
                    self.sel = (ms, ms);
                }
                return Some(ImeOp::SetComposition(String::new(), None));
            }
            if self.sel.0 != self.sel.1 {
                let (s, e) = self.ordered_sel();
                return self.apply_replace(s, e, "");
            }
            return None;
        }

        let (target_start, target_end) = self.marked.unwrap_or(self.sel);
        let (target_start, target_end) = ordered_clamped(&self.text, target_start, target_end);
        self.text
            .replace_range(target_start..target_end, marked_text);
        let marked_end = target_start + marked_text.len();
        self.marked = Some((target_start, marked_end));

        let (rel_start, rel_end) = if selected_location_utf16 >= not_found_sentinel {
            (marked_text.len(), marked_text.len())
        } else {
            let rel_start = shift_utf16(
                marked_text,
                0,
                isize::try_from(selected_location_utf16).unwrap_or(isize::MAX),
            );
            let rel_end = if selected_length_utf16 >= not_found_sentinel {
                marked_text.len()
            } else {
                shift_utf16(
                    marked_text,
                    rel_start,
                    isize::try_from(selected_length_utf16).unwrap_or(isize::MAX),
                )
            };
            (rel_start, rel_end)
        };
        self.sel = (target_start + rel_start, target_start + rel_end);
        Some(ImeOp::SetComposition(
            marked_text.to_owned(),
            Some((rel_start, rel_end)),
        ))
    }

    pub(crate) fn unmark_text(&mut self) -> Option<ImeOp> {
        self.marked.take().map(|_| ImeOp::FinishComposition)
    }

    pub(crate) fn set_selection(&mut self, start: usize, end: usize) -> ImeOp {
        let (s, e) = ordered_clamped(&self.text, start, end);
        self.sel = (s, e);
        ImeOp::SetSelection(s, e)
    }

    pub(crate) fn selected_slice_for_copy(&self) -> Option<&str> {
        if self.keyboard.keyboard_type.is_password() {
            return None;
        }
        let (s, e) = self.ordered_sel();
        (s < e).then(|| self.text.get(s..e)).flatten()
    }

    pub(crate) fn can_cut_or_copy(&self) -> bool {
        !self.keyboard.keyboard_type.is_password() && self.sel.0 != self.sel.1
    }

    pub(crate) fn can_select_all(&self) -> bool {
        !self.text.is_empty() && self.ordered_sel() != (0, self.text.len())
    }

    pub(crate) fn can_delete(&self) -> bool {
        self.sel.0 != self.sel.1
    }
}

fn ordered_range(a: usize, b: usize, len: usize) -> (usize, usize) {
    let a = a.min(len);
    let b = b.min(len);
    (a.min(b), a.max(b))
}

fn ordered_clamped(text: &str, a: usize, b: usize) -> (usize, usize) {
    let (a, b) = ordered_range(a, b, text.len());
    (text.floor_char_boundary(a), text.floor_char_boundary(b))
}

fn mirror() -> &'static Mutex<ImeMirrorState> {
    static M: OnceLock<Mutex<ImeMirrorState>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(ImeMirrorState::default()))
}

pub(crate) fn sync_mirror_state(state: ImeEditorState) -> Option<MirrorSyncResult> {
    mirror().lock().ok().map(|mut m| m.sync(state))
}

pub(crate) fn with_mirror<R: Default>(f: impl FnOnce(&ImeMirrorState) -> R) -> R {
    mirror().lock().map_or_default(|m| f(&m))
}

pub(crate) fn mutate_mirror<R>(f: impl FnOnce(&mut ImeMirrorState) -> R) -> Option<R> {
    mirror().lock().ok().map(|mut m| f(&mut m))
}

fn caret_geom() -> &'static Mutex<Option<ImeCaretGeometry>> {
    static G: OnceLock<Mutex<Option<ImeCaretGeometry>>> = OnceLock::new();
    G.get_or_init(|| Mutex::new(None))
}

fn field_bounds_slot() -> &'static Mutex<Option<Rect>> {
    static B: OnceLock<Mutex<Option<Rect>>> = OnceLock::new();
    B.get_or_init(|| Mutex::new(None))
}

pub(crate) fn set_caret_geometry(geometry: Option<ImeCaretGeometry>) {
    if let Ok(mut g) = caret_geom().lock() {
        *g = geometry;
    }
}

pub(crate) fn read_caret_geom() -> Option<ImeCaretGeometry> {
    caret_geom().lock().ok().and_then(|g| g.clone())
}

pub(crate) fn set_field_bounds(bounds: Option<Rect>) {
    if let Ok(mut b) = field_bounds_slot().lock() {
        *b = bounds;
    }
}

pub(crate) fn read_field_bounds() -> Option<Rect> {
    field_bounds_slot().lock().ok().and_then(|b| *b)
}

pub(crate) fn character_for_byte(text: &str, byte: usize) -> usize {
    text.char_indices()
        .take_while(|(offset, _)| *offset < byte)
        .count()
}

pub(crate) fn byte_for_point(geom: &ImeCaretGeometry, text: &str, point: (f32, f32)) -> usize {
    let position = Point::new(point.0, point.1);
    geom.closest_character(position)
        .and_then(|character| text.char_indices().nth(character))
        .map_or(text.len(), |(byte, _)| byte)
}

pub(crate) fn range_window_rect(
    geom: Option<&ImeCaretGeometry>,
    field_bounds: Option<Rect>,
    text: &str,
    start_byte: usize,
    end_byte: usize,
) -> Option<Rect> {
    if let Some(geom) = geom.filter(|g| !g.caret_xs().is_empty()) {
        let s = character_for_byte(text, start_byte);
        let e = character_for_byte(text, end_byte);
        return Some(geom.range_rect(s, e));
    }
    field_bounds
}

pub(crate) fn selection_window_rects(
    geom: Option<&ImeCaretGeometry>,
    field_bounds: Option<Rect>,
    text: &str,
    start_byte: usize,
    end_byte: usize,
) -> Vec<Rect> {
    if start_byte >= end_byte {
        return Vec::new();
    }
    if let Some(geom) = geom.filter(|g| !g.caret_xs().is_empty()) {
        let s = character_for_byte(text, start_byte);
        let e = character_for_byte(text, end_byte);
        let rects = geom.selection_rects(s, e);
        if !rects.is_empty() {
            return rects;
        }
        return vec![geom.range_rect(s, e)];
    }
    field_bounds.into_iter().collect()
}

pub(crate) fn supports_ios_edit_menu(request: TextMenuRequest) -> bool {
    request.mutability == TextMenuMutability::Editable
        && [
            TextMenuAction::Cut,
            TextMenuAction::Copy,
            TextMenuAction::Paste,
            TextMenuAction::SelectAll,
            TextMenuAction::Delete,
        ]
        .into_iter()
        .any(|action| request.actions.contains(action))
}

pub(crate) fn edit_menu_anchor_point(request: TextMenuRequest) -> Point {
    request.pointer_position.unwrap_or_else(|| {
        Point::new(
            request.anchor_rect.x + request.anchor_rect.width * 0.5,
            request.anchor_rect.y + request.anchor_rect.height * 0.5,
        )
    })
}

pub(crate) fn caret_window_rect(
    geom: Option<&ImeCaretGeometry>,
    field_bounds: Option<Rect>,
    text: &str,
    byte: usize,
) -> Option<Rect> {
    range_window_rect(geom, field_bounds, text, byte, byte)
}

pub(crate) fn shift_utf16(text: &str, from: usize, count: isize) -> usize {
    let from = text.floor_char_boundary(from.min(text.len()));
    if count >= 0 {
        let mut remaining = count.unsigned_abs();
        let mut byte = from;
        for ch in text.get(from..).unwrap_or("").chars() {
            if remaining == 0 {
                break;
            }
            let u = ch.len_utf16();
            if remaining < u {
                break;
            }
            remaining -= u;
            byte += ch.len_utf8();
        }
        byte
    } else {
        let mut remaining = count.unsigned_abs();
        let mut byte = from;
        for ch in text.get(..from).unwrap_or("").chars().rev() {
            if remaining == 0 {
                break;
            }
            let u = ch.len_utf16();
            if remaining < u {
                break;
            }
            remaining -= u;
            byte -= ch.len_utf8();
        }
        byte
    }
}

pub(crate) fn utf16_offset(text: &str, from: usize, to: usize) -> isize {
    let from = text.floor_char_boundary(from.min(text.len()));
    let to = text.floor_char_boundary(to.min(text.len()));
    if from <= to {
        let units: usize = text
            .get(from..to)
            .unwrap_or("")
            .chars()
            .map(char::len_utf16)
            .sum();
        isize::try_from(units).unwrap_or(isize::MAX)
    } else {
        let units: usize = text
            .get(to..from)
            .unwrap_or("")
            .chars()
            .map(char::len_utf16)
            .sum();
        -isize::try_from(units).unwrap_or(isize::MAX)
    }
}

fn ops() -> &'static Mutex<Vec<ImeOp>> {
    static Q: OnceLock<Mutex<Vec<ImeOp>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(Vec::new()))
}

pub(crate) fn apply_ime_ops(
    shell: &mut cranpose_app_shell::AppShell<cranpose_render_wgpu::WgpuRenderer>,
) {
    for op in take_ime_ops() {
        match op {
            ImeOp::Replace(start, end, text) => {
                shell.on_ime_set_selection(start, end);
                shell.on_paste(&text);
            }
            ImeOp::SetComposition(text, cursor) => {
                shell.on_ime_preedit(&text, cursor);
                if let Some((rel_start, rel_end)) = cursor
                    && rel_start != rel_end
                    && let Some(state) = shell.ime_editor_state()
                    && let Some((comp_start, _)) = state.composition
                {
                    shell.on_ime_set_selection(comp_start + rel_start, comp_start + rel_end);
                }
            }
            ImeOp::FinishComposition => {
                shell.on_ime_finish_composing();
            }
            ImeOp::SetSelection(start, end) => {
                shell.on_ime_set_selection(start, end);
            }
            ImeOp::MenuAction(action) => {
                let _ = shell.on_text_menu_action(action);
            }
            ImeOp::Action => {
                shell.on_ime_action(ImeAction::Default);
            }
            ImeOp::Key(event) => {
                shell.on_key_event(&event);
            }
        }
    }
}

pub(crate) fn take_ime_ops() -> Vec<ImeOp> {
    ops().lock().map_or_default(|mut q| std::mem::take(&mut *q))
}

pub(crate) type WakeFn = Box<dyn Fn() + Send + Sync>;

fn wake_slot() -> &'static Mutex<Option<WakeFn>> {
    static W: OnceLock<Mutex<Option<WakeFn>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(None))
}

pub(crate) fn set_wake(wake: WakeFn) {
    if let Ok(mut w) = wake_slot().lock() {
        *w = Some(wake);
    }
}

pub(crate) fn queue_op(op: ImeOp) {
    if let Ok(mut q) = ops().lock() {
        q.push(op);
    }
    wake();
}

pub(crate) fn wake() {
    if let Ok(w) = wake_slot().lock()
        && let Some(wake) = w.as_ref()
    {
        wake();
    }
}

const KEYBOARD_POLL_BURST: u32 = 45;
static POLL_FRAMES: AtomicU32 = AtomicU32::new(0);
static KEYBOARD_HIDING: AtomicBool = AtomicBool::new(false);
static KEYBOARD_BOTTOM_INSET_BITS: AtomicU32 = AtomicU32::new(0);
static HAS_NOTIFICATION_INSET: AtomicBool = AtomicBool::new(false);
static KEYBOARD_INSET_DIRTY: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_keyboard_hiding(hiding: bool) {
    KEYBOARD_HIDING.store(hiding, Ordering::Release);
    if hiding {
        KEYBOARD_BOTTOM_INSET_BITS.store(0.0_f32.to_bits(), Ordering::Release);
    }
    POLL_FRAMES.store(KEYBOARD_POLL_BURST, Ordering::Relaxed);
    KEYBOARD_INSET_DIRTY.store(true, Ordering::Release);
    wake();
}

pub(crate) fn store_notification_inset(overlap: f32) {
    if overlap > 0.5 {
        KEYBOARD_HIDING.store(false, Ordering::Release);
    }
    KEYBOARD_BOTTOM_INSET_BITS.store(overlap.to_bits(), Ordering::Release);
    HAS_NOTIFICATION_INSET.store(true, Ordering::Release);
    KEYBOARD_INSET_DIRTY.store(true, Ordering::Release);
    wake();
}

pub(crate) fn cached_keyboard_bottom_inset() -> Option<f32> {
    if KEYBOARD_HIDING.load(Ordering::Acquire) {
        return Some(0.0);
    }
    if HAS_NOTIFICATION_INSET.load(Ordering::Acquire) {
        return Some(f32::from_bits(
            KEYBOARD_BOTTOM_INSET_BITS.load(Ordering::Acquire),
        ));
    }
    None
}

pub(crate) fn keyboard_poll_active() -> bool {
    let dirty = KEYBOARD_INSET_DIRTY.swap(false, Ordering::AcqRel);
    let remaining = POLL_FRAMES.load(Ordering::Relaxed);
    if remaining > 0 {
        POLL_FRAMES.store(remaining - 1, Ordering::Relaxed);
        return true;
    }
    dirty
}

#[cfg(test)]
#[path = "tests/ime_mirror_tests.rs"]
mod tests;
