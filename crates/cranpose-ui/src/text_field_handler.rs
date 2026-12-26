use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::MutableState;
use cranpose_foundation::text::{
    InputTransformation, TextFieldBuffer, TextFieldLineLimits, TextFieldState,
};
use cranpose_ui_graphics::{Point, Rect, WindowCoordinates};

use crate::{
    clipboard_session::clipboard_can_paste,
    text::{AnnotatedString, TextStyle, measure_text},
    text_field_focus::{ImeCaretGeometry, ImeLineGeometry},
    text_field_input::{KeyInput, handle_key_event_impl, is_context_menu_key},
    text_field_lines::FieldLines,
    text_field_modifier_node::TextFieldRefs,
    text_field_pan::CURSOR_WIDTH,
    text_field_pointer::FieldTouch,
    text_menu_session::{
        TextMenuAction, TextMenuActions, TextMenuMutability, TextMenuPrivacy, TextMenuRequest,
        dismiss_text_menu, present_text_menu,
    },
    text_selection::LineAffinity,
};

pub(crate) struct InputRefs {
    pub keyboard_options: Rc<Cell<crate::KeyboardOptions>>,
    pub keyboard_action: Rc<RefCell<Option<crate::KeyboardActionHandler>>>,
    pub transformation: Rc<RefCell<Option<InputTransformation>>>,
    pub secure: bool,
    pub touch: MutableState<FieldTouch>,
    pub menu_open: Rc<Cell<bool>>,
}

#[derive(Clone)]
pub(crate) struct CaretGeometryRefs {
    pub window: Rc<Cell<WindowCoordinates>>,
    pub content_origin: Rc<RefCell<crate::modifier::CoordinatorRect>>,
    pub pan: Rc<crate::text_field_pan::FieldPan>,
    pub wrap_width: Rc<Cell<Option<f32>>>,
    pub presentation: Rc<crate::text_field_presentation::PresentationCache>,
    pub style: TextStyle,
}

pub(crate) struct TextFieldHandler {
    state: TextFieldState,
    node_id: Option<cranpose_core::NodeId>,
    target_node: Option<cranpose_core::NodeId>,
    line_limits: TextFieldLineLimits,
    show_keyboard_on_focus: bool,
    input: InputRefs,
    geometry: CaretGeometryRefs,
}

pub(crate) fn field_menu_actions(
    state: TextFieldState,
    privacy: TextMenuPrivacy,
) -> TextMenuActions {
    let selection = state.selection();
    let mut actions = TextMenuActions::EMPTY;
    if !selection.collapsed() {
        if privacy == TextMenuPrivacy::Plain {
            actions.insert(TextMenuAction::Cut);
            actions.insert(TextMenuAction::Copy);
        }
        actions.insert(TextMenuAction::Delete);
    }
    if clipboard_can_paste() {
        actions.insert(TextMenuAction::Paste);
    }
    if selection.max() - selection.min() < state.with_text(str::len) {
        actions.insert(TextMenuAction::SelectAll);
    }
    if state.can_undo() {
        actions.insert(TextMenuAction::Undo);
    }
    if state.can_redo() {
        actions.insert(TextMenuAction::Redo);
    }
    actions
}

pub(crate) fn field_window_anchor_rect(
    state: TextFieldState,
    geometry: &CaretGeometryRefs,
) -> Rect {
    let presentation = geometry.presentation.get(state);
    let selection = state.selection();
    let lines = FieldLines::of(
        &presentation.shown,
        &geometry.style,
        geometry.wrap_width.get(),
    );
    let content = geometry.content_origin.borrow().origin();
    let pan = geometry.pan.offset();
    let dx = content.x - pan.x;
    let dy = content.y - pan.y;
    let local_rect = if !selection.collapsed() {
        let (start, end) = presentation.range_to_shown(selection);
        lines
            .range_rects(start..end)
            .first()
            .copied()
            .map(|rect| rect.translate(dx, dy))
    } else {
        None
    }
    .unwrap_or_else(|| {
        let at = presentation.to_shown(geometry.pan.moved_end(selection));
        let caret = lines.caret(at, LineAffinity::Upstream).translate(dx, dy);
        Rect {
            width: CURSOR_WIDTH,
            ..caret
        }
    });
    geometry
        .window
        .get()
        .local_to_window
        .bounds_for_rect(local_rect)
}

pub(crate) fn field_menu_request(
    state: TextFieldState,
    geometry: &CaretGeometryRefs,
    privacy: TextMenuPrivacy,
    pointer_position: Option<Point>,
) -> TextMenuRequest {
    TextMenuRequest {
        anchor_rect: field_window_anchor_rect(state, geometry),
        pointer_position,
        actions: field_menu_actions(state, privacy),
        mutability: TextMenuMutability::Editable,
        privacy,
    }
}

impl TextFieldHandler {
    pub(crate) fn from_refs(
        state: TextFieldState,
        refs: &TextFieldRefs,
        line_limits: TextFieldLineLimits,
        style: &TextStyle,
    ) -> Rc<Self> {
        Self::new(
            state,
            refs.node_id.get(),
            refs.focus_node.get(),
            line_limits,
            refs.show_keyboard_on_focus(),
            InputRefs {
                keyboard_options: Rc::clone(&refs.keyboard_options),
                keyboard_action: Rc::clone(&refs.keyboard_action),
                transformation: Rc::clone(&refs.input_transformation),
                secure: refs.is_secure(),
                touch: refs.touch,
                menu_open: Rc::clone(&refs.menu_open),
            },
            CaretGeometryRefs {
                window: Rc::clone(&refs.window),
                content_origin: Rc::clone(&refs.content_origin),
                pan: Rc::clone(&refs.pan),
                wrap_width: Rc::clone(&refs.wrap_width),
                presentation: Rc::clone(&refs.presentation),
                style: style.clone(),
            },
        )
    }

    pub(crate) fn new(
        state: TextFieldState,
        node_id: Option<cranpose_core::NodeId>,
        target_node: Option<cranpose_core::NodeId>,
        line_limits: TextFieldLineLimits,
        show_keyboard_on_focus: bool,
        input: InputRefs,
        geometry: CaretGeometryRefs,
    ) -> Rc<Self> {
        Rc::new(Self {
            state,
            node_id,
            target_node,
            line_limits,
            show_keyboard_on_focus,
            input,
            geometry,
        })
    }

    fn single_line(&self) -> bool {
        matches!(self.line_limits, TextFieldLineLimits::SingleLine)
    }

    fn edit_as_user(&self, f: impl FnOnce(&mut TextFieldBuffer)) {
        self.state
            .edit_as_user(self.input.transformation.borrow().as_ref(), f);
    }

    fn selected_text(&self) -> Option<(cranpose_foundation::text::TextRange, String)> {
        let selection = self.state.selection();
        if selection.collapsed() || self.input.secure {
            return None;
        }
        self.state.with_text(|text| {
            let selected = selection.safe_slice(text);
            (!selected.is_empty()).then(|| (selection, selected.to_owned()))
        })
    }

    fn on_text_mutated(&self) {
        crate::cursor_animation::reset_cursor_blink();
        if let Some(node_id) = self.node_id {
            crate::schedule_layout_repass(node_id);
        }
        crate::request_render_invalidation();
    }

    fn open_context_menu_from_keyboard(&self) {
        let privacy = if self.input.secure {
            TextMenuPrivacy::Secure
        } else {
            TextMenuPrivacy::Plain
        };
        let request = field_menu_request(self.state, &self.geometry, privacy, None);
        if present_text_menu(request) {
            self.input.touch.update(|touch| {
                touch.dismissals = touch.dismissals.wrapping_add(1);
            });
        } else {
            let anchor = request.anchor_rect;
            let point = Point::new(anchor.x + anchor.width * 0.5, anchor.y);
            self.input.touch.update(|touch| {
                touch.clicks = touch.clicks.wrapping_add(1);
                touch.clicked = point;
            });
        }
        crate::request_render_invalidation();
    }
}

impl crate::text_field_focus::FocusedTextFieldHandler for TextFieldHandler {
    fn node_id(&self) -> Option<cranpose_core::NodeId> {
        self.node_id
    }

    fn target_node(&self) -> Option<cranpose_core::NodeId> {
        self.target_node
    }

    fn show_keyboard_on_focus(&self) -> bool {
        self.show_keyboard_on_focus
    }

    fn handle_key(&self, event: &crate::key_event::KeyEvent) -> bool {
        use crate::key_event::{Key, KeyEventType};

        if event.type_() != KeyEventType::KeyDown {
            return false;
        }

        if is_context_menu_key(event) {
            self.open_context_menu_from_keyboard();
            return true;
        }

        if event.key() == Key::Escape && self.input.menu_open.get() {
            self.input.menu_open.set(false);
            self.input.touch.update(|touch| {
                touch.dismissals = touch.dismissals.wrapping_add(1);
            });
            dismiss_text_menu();
            crate::request_render_invalidation();
            return true;
        }

        if matches!(event.key(), Key::Enter | Key::NumPadEnter) && self.single_line() {
            return self.perform_ime_action(crate::ImeAction::Default);
        }

        let revision_before = self.state.text_revision();
        let consumed = handle_key_event_impl(
            &self.state,
            event,
            &KeyInput {
                line_limits: self.line_limits,
                transformation: self.input.transformation.borrow().as_ref(),
                style: &self.geometry.style,
                wrap_width: self.geometry.wrap_width.get(),
                viewport_height: self.geometry.window.get().size.height,
                platform: crate::text_input_session::text_editing_platform(),
            },
        );

        if consumed {
            if self.state.text_revision() != revision_before {
                dismiss_text_menu();
            }
            self.on_text_mutated();
        }

        consumed
    }

    fn insert_text(&self, text: &str) {
        self.edit_as_user(|buffer| buffer.insert(text));
        dismiss_text_menu();
        self.on_text_mutated();
    }

    fn delete_surrounding(&self, before_bytes: usize, after_bytes: usize) {
        if before_bytes == 0 && after_bytes == 0 {
            return;
        }

        self.edit_as_user(|buffer| buffer.delete_surrounding(before_bytes, after_bytes));
        self.state.set_desired_x(None);
        dismiss_text_menu();
        self.on_text_mutated();
    }

    fn copy_selection(&self) -> Option<String> {
        self.selected_text().map(|(_, text)| text)
    }

    fn cut_selection(&self) -> Option<String> {
        let (selection, text) = self.selected_text()?;
        self.edit_as_user(|buffer| buffer.delete(selection));
        dismiss_text_menu();
        self.on_text_mutated();
        Some(text)
    }

    fn delete_selection(&self) -> bool {
        let selection = self.state.selection();
        if selection.collapsed() {
            return false;
        }
        self.edit_as_user(|buffer| buffer.delete(selection));
        self.state.set_desired_x(None);
        dismiss_text_menu();
        self.on_text_mutated();
        true
    }

    fn undo(&self) -> bool {
        if !self.state.can_undo() {
            return false;
        }
        self.state.undo();
        self.state.set_desired_x(None);
        dismiss_text_menu();
        self.on_text_mutated();
        true
    }

    fn redo(&self) -> bool {
        if !self.state.can_redo() {
            return false;
        }
        self.state.redo();
        self.state.set_desired_x(None);
        dismiss_text_menu();
        self.on_text_mutated();
        true
    }

    fn set_composition(&self, text: &str, cursor: Option<(usize, usize)>) {
        self.edit_as_user(|buffer| {
            if text.is_empty() {
                if let Some(range) = buffer.composition() {
                    buffer.delete(range);
                }
                buffer.set_composition(None);
            } else {
                let target = buffer.composition().unwrap_or_else(|| buffer.selection());
                let insert_pos = target.min();
                let comp_end = insert_pos + text.len();

                buffer.replace(target, text);

                let comp_range = cranpose_foundation::text::TextRange::new(insert_pos, comp_end);
                buffer.set_composition(Some(comp_range));

                if let Some((cursor_start, _cursor_end)) = cursor {
                    let cursor_pos = insert_pos + cursor_start.min(text.len());
                    buffer.place_cursor_before_char(cursor_pos);
                }
            }
        });

        self.on_text_mutated();
    }

    fn finish_composition(&self) {
        if self.state.composition().is_none() {
            return;
        }
        self.state.edit(|buffer| {
            buffer.set_composition(None);
        });
        crate::request_render_invalidation();
    }

    fn set_composing_region(&self, start_bytes: usize, end_bytes: usize) {
        self.state.edit(|buffer| {
            let text = buffer.text();
            let start = text.floor_char_boundary(start_bytes.min(end_bytes));
            let end = text.floor_char_boundary(start_bytes.max(end_bytes));
            if start == end {
                buffer.set_composition(None);
            } else {
                buffer.set_composition(Some(cranpose_foundation::text::TextRange::new(start, end)));
            }
        });
        crate::request_render_invalidation();
    }

    fn select_all(&self) {
        self.state.edit(TextFieldBuffer::select_all);
        crate::request_render_invalidation();
    }

    fn set_selection(&self, start_bytes: usize, end_bytes: usize) {
        let (start, end) = self.state.with_text(|text| {
            (
                text.floor_char_boundary(start_bytes.min(end_bytes)),
                text.floor_char_boundary(start_bytes.max(end_bytes)),
            )
        });
        self.state
            .set_selection(cranpose_foundation::text::TextRange::new(start, end));
        crate::cursor_animation::reset_cursor_blink();
        crate::request_render_invalidation();
    }

    fn editor_state(&self) -> Option<crate::text_field_focus::ImeEditorState> {
        let value = self.state.value();
        Some(crate::text_field_focus::ImeEditorState {
            selection_start: value.selection.min(),
            selection_end: value.selection.max(),
            composition: value.composition.map(|range| (range.min(), range.max())),
            text: value.text,
            single_line: self.single_line(),
            keyboard_options: self.input.keyboard_options.get(),
        })
    }

    fn perform_ime_action(&self, action: crate::ImeAction) -> bool {
        let field_action = self.input.keyboard_options.get().ime_action;
        let action = match action {
            crate::ImeAction::Default => field_action,
            action => action,
        }
        .resolve(self.single_line());
        self.finish_composition();
        if action == crate::ImeAction::None {
            if self.single_line() {
                return false;
            }
            self.insert_text("\n");
            return true;
        }
        let handler = self.input.keyboard_action.borrow().clone();
        crate::keyboard_options::run_keyboard_action(action, handler.as_ref());
        true
    }

    fn caret_geometry(&self) -> Option<ImeCaretGeometry> {
        let g = &self.geometry;
        let presentation = g.presentation.get(self.state);
        let content = g.content_origin.borrow().origin();
        let pan = g.pan.offset();
        let base_x = content.x - pan.x;
        let base_y = content.y - pan.y;
        let fallback_line_height = measure_text(&AnnotatedString::from("Ag"), &g.style).line_height;

        let field_lines = FieldLines::of(&presentation.shown, &g.style, g.wrap_width.get());
        let layout = field_lines.layout();

        let shown_offsets: Vec<usize> = self.state.with_text(|text| {
            std::iter::once(0)
                .chain(text.char_indices().map(|(index, ch)| index + ch.len_utf8()))
                .map(|offset| presentation.to_shown(offset))
                .collect()
        });

        let mut caret_xs = Vec::with_capacity(shown_offsets.len());
        let mut caret_lines = Vec::with_capacity(shown_offsets.len());
        for &shown_offset in &shown_offsets {
            let line = field_lines.line_at(shown_offset, LineAffinity::Upstream);
            caret_xs.push(base_x + layout.horizontal_position_on_line(line, shown_offset));
            caret_lines.push(line);
        }

        let line_count = field_lines.line_count();
        let mut lines = Vec::with_capacity(line_count);
        for line_index in 0..line_count {
            let range = field_lines.line_range(line_index);
            let (covered_top, covered_height) = field_lines.covered(line_index);
            let char_start = shown_offsets
                .iter()
                .position(|&offset| offset >= range.start)
                .unwrap_or_else(|| shown_offsets.len().saturating_sub(1));
            let char_end = shown_offsets
                .iter()
                .rposition(|&offset| offset <= range.end)
                .unwrap_or(char_start)
                .max(char_start);
            lines.push(ImeLineGeometry {
                char_start,
                char_end,
                top: base_y + covered_top,
                height: covered_height.max(1.0),
                left: base_x + layout.line_left(line_index),
                right: base_x + layout.line_right(line_index),
            });
        }

        let (top, line_height) = lines
            .first()
            .map_or((base_y, fallback_line_height), |line| {
                (line.top, line.height)
            });

        Some(ImeCaretGeometry {
            caret_xs,
            top,
            line_height,
            local_to_window: g.window.get().local_to_window,
            lines,
            caret_lines,
        })
    }

    fn caret_rect(&self) -> Option<Rect> {
        let g = &self.geometry;
        let presentation = g.presentation.get(self.state);
        let at = presentation.to_shown(g.pan.moved_end(self.state.selection()));
        let lines = FieldLines::of(&presentation.shown, &g.style, g.wrap_width.get());
        let content = g.content_origin.borrow().origin();
        let pan = g.pan.offset();
        let caret = lines
            .caret(at, LineAffinity::Upstream)
            .translate(content.x - pan.x, content.y - pan.y);
        Some(Rect {
            width: CURSOR_WIDTH,
            ..caret
        })
    }

    fn window_bounds(&self) -> Option<Rect> {
        let window = self.geometry.window.get();
        (window.size.width > 0.0 && window.size.height > 0.0).then(|| window.bounds())
    }
}

#[cfg(test)]
#[path = "tests/text_field_handler_tests.rs"]
mod tests;
