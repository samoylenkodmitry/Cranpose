use cranpose_app_shell::ImeEditorState;
use cranpose_ui::{
    Rect, TextMenuAction, TextMenuMutability, TextMenuPrivacy, TextMenuRequest,
    text_field_focus::ImeCaretGeometry,
};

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

    pub(crate) fn into_menu_action(self) -> TextMenuAction {
        match self {
            Self::Cut => TextMenuAction::Cut,
            Self::Copy => TextMenuAction::Copy,
            Self::Paste => TextMenuAction::Paste,
            Self::SelectAll => TextMenuAction::SelectAll,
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

impl AndroidActionMenuOptions {
    pub(crate) fn from_request(bounds: [i32; 4], request: &TextMenuRequest) -> Option<Self> {
        if request.mutability != TextMenuMutability::Editable {
            return None;
        }
        let is_secure = request.privacy == TextMenuPrivacy::Secure;
        let options = Self {
            bounds,
            can_cut: !is_secure && request.actions.contains(TextMenuAction::Cut),
            can_copy: !is_secure && request.actions.contains(TextMenuAction::Copy),
            can_paste: request.actions.contains(TextMenuAction::Paste),
            can_select_all: request.actions.contains(TextMenuAction::SelectAll),
        };
        (options.can_cut || options.can_copy || options.can_paste || options.can_select_all)
            .then_some(options)
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "Android view and ActionMode content bounds use 32-bit pixel coordinates"
)]
fn to_i32(value: f64) -> i32 {
    value.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

pub(crate) fn physical_ltrb_rect(
    rect: Rect,
    scale: f32,
    offset_px: (f64, f64),
) -> Option<[i32; 4]> {
    if !scale.is_finite()
        || scale <= 0.0
        || !offset_px.0.is_finite()
        || !offset_px.1.is_finite()
        || ![rect.x, rect.y, rect.width, rect.height]
            .into_iter()
            .all(f32::is_finite)
    {
        return None;
    }
    let scale = f64::from(scale);
    let left = to_i32((f64::from(rect.x) * scale - offset_px.0).floor());
    let top = to_i32((f64::from(rect.y) * scale - offset_px.1).floor());
    let right = to_i32((f64::from(rect.x + rect.width.max(0.0)) * scale - offset_px.0).ceil());
    let bottom = to_i32((f64::from(rect.y + rect.height.max(0.0)) * scale - offset_px.1).ceil());
    Some([left, top, right.max(left + 1), bottom.max(top + 1)])
}

pub(crate) fn utf16_offset(text: &str, byte_offset: usize) -> i32 {
    let target = text.floor_char_boundary(byte_offset.min(text.len()));
    let count: usize = text.get(..target).unwrap_or("").encode_utf16().count();
    i32::try_from(count).unwrap_or(i32::MAX)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "Android CursorAnchorInfo insertion coordinates are 32-bit floats"
)]
fn to_f32(value: f64) -> f32 {
    value as f32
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
    let rect = if let Some(geom) = geometry.filter(|g| !g.caret_xs().is_empty()) {
        let target = state.selection_end.min(state.text.len());
        let char_index = state
            .text
            .char_indices()
            .take_while(|(byte, _)| *byte < target)
            .count();
        geom.caret_rect(char_index)
    } else {
        field_bounds?
    };
    let scale = f64::from(scale);
    let insertion_x = to_f32(f64::from(rect.x) * scale - offset_px.0);
    let insertion_top = to_f32(f64::from(rect.y) * scale - offset_px.1);
    let insertion_bottom = to_f32(f64::from(rect.y + rect.height) * scale - offset_px.1);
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
    let before_bytes: usize = text
        .get(..start_byte)
        .unwrap_or("")
        .chars()
        .rev()
        .take(before_code_points)
        .map(char::len_utf8)
        .sum();
    let after_bytes: usize = text
        .get(end_byte..)
        .unwrap_or("")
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
            .map_or_else(
                || state.selection_start.min(state.selection_end),
                |(s, e)| s.min(e),
            )
            .min(len);
        utf16_offset(&state.text, span_start)
    });
    let inserted_utf16 = utf16_offset(inserted, inserted.len());
    let target_i32 = if new_cursor_position > 0 {
        start_utf16
            .saturating_add(inserted_utf16)
            .saturating_add(new_cursor_position.saturating_sub(1))
    } else {
        start_utf16.saturating_add(new_cursor_position)
    };
    let target_utf16 = usize::try_from(target_i32).unwrap_or(0);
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
        let extra = usize::try_from(new_cursor_position.saturating_sub(1)).unwrap_or(0);
        before_utf16
            .saturating_add(comp_utf16)
            .saturating_add(extra)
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
