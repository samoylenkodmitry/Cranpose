use cranpose_app_shell::ImeEditorState;
use cranpose_ui::{Rect, text_field_focus::ImeCaretGeometry};

pub(crate) const TEXT_ACTION_CUT: i32 = 1;
pub(crate) const TEXT_ACTION_COPY: i32 = 2;
pub(crate) const TEXT_ACTION_PASTE: i32 = 3;
pub(crate) const TEXT_ACTION_SELECT_ALL: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AndroidTextAction {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl AndroidTextAction {
    pub(crate) fn from_wire(code: i32) -> Option<Self> {
        match code {
            TEXT_ACTION_CUT => Some(Self::Cut),
            TEXT_ACTION_COPY => Some(Self::Copy),
            TEXT_ACTION_PASTE => Some(Self::Paste),
            TEXT_ACTION_SELECT_ALL => Some(Self::SelectAll),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CursorAnchorSnapshot {
    pub(crate) insertion_x: f32,
    pub(crate) insertion_top: f32,
    pub(crate) insertion_baseline: f32,
    pub(crate) insertion_bottom: f32,
    pub(crate) comp_start_utf16: i32,
    pub(crate) comp_end_utf16: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AndroidActionMenuOptions {
    pub(crate) bounds: [i32; 4],
    pub(crate) can_cut: bool,
    pub(crate) can_copy: bool,
    pub(crate) can_paste: bool,
    pub(crate) can_select_all: bool,
}

pub(crate) fn utf16_offset(text: &str, byte_offset: usize) -> i32 {
    let mut offset = byte_offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    text[..offset].encode_utf16().count() as i32
}

pub(crate) fn cursor_anchor_from_geometry(
    state: &ImeEditorState,
    geometry: Option<&ImeCaretGeometry>,
    field_bounds: Option<Rect>,
    scale: f32,
    offset_px: (f64, f64),
) -> Option<CursorAnchorSnapshot> {
    if !scale.is_finite() || scale <= 0.0 || !offset_px.0.is_finite() || !offset_px.1.is_finite() {
        return None;
    }
    let rect = if let Some(geom) = geometry.filter(|g| !g.caret_xs.is_empty()) {
        let char_index = state.text[..state.selection_end.min(state.text.len())]
            .chars()
            .count();
        geom.caret_rect(char_index)
    } else {
        field_bounds?
    };
    let scale = f64::from(scale);
    let insertion_x = (f64::from(rect.x) * scale - offset_px.0) as f32;
    let insertion_top = (f64::from(rect.y) * scale - offset_px.1) as f32;
    let insertion_bottom = (f64::from(rect.y + rect.height) * scale - offset_px.1) as f32;
    let insertion_baseline = insertion_top + (insertion_bottom - insertion_top) * 0.8;
    if ![
        insertion_x,
        insertion_top,
        insertion_baseline,
        insertion_bottom,
    ]
    .into_iter()
    .all(f32::is_finite)
    {
        return None;
    }
    let (comp_start_utf16, comp_end_utf16) = match state.composition {
        Some((start, end)) => (
            utf16_offset(&state.text, start.min(end)),
            utf16_offset(&state.text, start.max(end)),
        ),
        None => (-1, -1),
    };
    Some(CursorAnchorSnapshot {
        insertion_x,
        insertion_top,
        insertion_baseline,
        insertion_bottom,
        comp_start_utf16,
        comp_end_utf16,
    })
}

pub(crate) fn delete_surrounding_code_points_bytes(
    text: &str,
    sel_start_utf16: usize,
    sel_end_utf16: usize,
    before_code_points: usize,
    after_code_points: usize,
) -> (usize, usize) {
    let start_byte = byte_offset_for_utf16_clamped(text, sel_start_utf16.min(sel_end_utf16));
    let end_byte = byte_offset_for_utf16_clamped(text, sel_start_utf16.max(sel_end_utf16));
    let before_bytes: usize = text[..start_byte]
        .chars()
        .rev()
        .take(before_code_points)
        .map(char::len_utf8)
        .sum();
    let after_bytes: usize = text[end_byte..]
        .chars()
        .take(after_code_points)
        .map(char::len_utf8)
        .sum();
    (before_bytes, after_bytes)
}

pub(crate) fn commit_cursor_byte_offset(
    before: Option<&ImeEditorState>,
    inserted: &str,
    after_text: &str,
    new_cursor_position: i32,
) -> usize {
    let start_utf16 = before.map_or(0, |state| {
        let len = state.text.len();
        let span_start = state
            .composition
            .map(|(s, e)| s.min(e))
            .unwrap_or_else(|| state.selection_start.min(state.selection_end))
            .min(len);
        utf16_offset(&state.text, span_start)
    });
    let inserted_utf16 = utf16_offset(inserted, inserted.len());
    let target_utf16 = if new_cursor_position > 0 {
        start_utf16 + inserted_utf16 + (new_cursor_position - 1)
    } else {
        start_utf16 + new_cursor_position
    }
    .max(0) as usize;
    byte_offset_for_utf16_clamped(after_text, target_utf16)
}

pub(crate) fn resolve_composing_cursor_bytes(
    before_comp: &str,
    composing: &str,
    after_comp: &str,
    new_cursor_position: i32,
) -> (usize, usize) {
    let before_utf16 = before_comp.encode_utf16().count();
    let comp_utf16 = composing.encode_utf16().count();
    let after_utf16 = after_comp.encode_utf16().count();
    let total_utf16 = before_utf16 + comp_utf16 + after_utf16;
    let abs_utf16 = if new_cursor_position > 0 {
        before_utf16
            .saturating_add(comp_utf16)
            .saturating_add((new_cursor_position - 1) as usize)
            .min(total_utf16)
    } else {
        before_utf16.saturating_sub(new_cursor_position.unsigned_abs() as usize)
    };
    let in_text_utf16 = abs_utf16.saturating_sub(before_utf16).min(comp_utf16);
    let cursor_in_text_bytes = byte_offset_for_utf16_clamped(composing, in_text_utf16);
    let mut full = String::with_capacity(before_comp.len() + composing.len() + after_comp.len());
    full.push_str(before_comp);
    full.push_str(composing);
    full.push_str(after_comp);
    let doc_bytes = byte_offset_for_utf16_clamped(&full, abs_utf16);
    (cursor_in_text_bytes, doc_bytes)
}

pub(crate) fn byte_offset_for_utf16_clamped(text: &str, target_utf16: usize) -> usize {
    let mut utf16 = 0usize;
    for (byte, ch) in text.char_indices() {
        let len = ch.len_utf16();
        if utf16 >= target_utf16 || utf16 + len > target_utf16 {
            return byte;
        }
        utf16 += len;
    }
    text.len()
}

#[cfg(test)]
#[path = "tests/text_input_wire_tests.rs"]
mod tests;
