use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::MutableState;
use cranpose_foundation::text::{
    InputTransformation, TextFieldBuffer, TextFieldLineLimits, TextFieldState, TextRange,
};
use cranpose_ui_graphics::{Point, Rect, WindowCoordinates};

use crate::{
    clipboard_session::clipboard_can_paste,
    ime_caret_geometry::ImeCaretGeometry,
    text::TextStyle,
    text_field_focus::FieldTextStamp,
    text_field_input::{KeyInput, handle_key_event_impl, is_context_menu_key},
    text_field_lines::FieldLines,
    text_field_modifier_node::TextFieldRefs,
    text_field_pointer::FieldTouch,
    text_menu_session::{TextMenuAction, TextMenuActions, TextMenuPrivacy, dismiss_text_menu},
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

impl CaretGeometryRefs {
    // The lines of the text of `state` as laid out now, and where they stand.
    fn caret_geometry(&self, state: TextFieldState) -> ImeCaretGeometry {
        let presentation = self.presentation.get(state);
        let (content, pan) = (self.content_origin.borrow().origin(), self.pan.offset());
        ImeCaretGeometry {
            lines: FieldLines::of(&presentation.shown, &self.style, self.wrap_width.get()),
            presentation,
            origin: Point::new(content.x - pan.x, content.y - pan.y),
            local_to_window: self.window.get().local_to_window,
        }
    }
}

fn field_window_anchor_rect(state: TextFieldState, geometry: &CaretGeometryRefs) -> Rect {
    let selection = state.selection();
    let lines = geometry.caret_geometry(state);
    let first = lines.line_rects(selection).next();
    first.unwrap_or_else(|| lines.caret_rect(geometry.pan.moved_end(selection)))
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

    fn selected_text(&self) -> Option<(TextRange, String)> {
        let selection = self.state.selection();
        if selection.collapsed() || self.input.secure {
            return None;
        }
        self.state.with_text(|text| {
            let selected = selection.safe_slice(text);
            (!selected.is_empty()).then(|| (selection, selected.to_owned()))
        })
    }

    // The text or the caret moved. The system's menu belongs to what they were.
    fn on_text_mutated(&self) {
        dismiss_text_menu();
        crate::cursor_animation::reset_cursor_blink();
        if let Some(node_id) = self.node_id {
            crate::schedule_layout_repass(node_id);
        }
        crate::request_render_invalidation();
    }

    fn open_context_menu_from_keyboard(&self) {
        let anchor = field_window_anchor_rect(self.state, &self.geometry);
        self.input.touch.update(|touch| {
            touch.clicks = touch.clicks.wrapping_add(1);
            touch.clicked = Point::new(anchor.x + anchor.width * 0.5, anchor.y);
        });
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
            self.on_text_mutated();
        }

        consumed
    }

    fn insert_text(&self, text: &str) {
        self.state.flush_undo_group();
        self.edit_as_user(|buffer| buffer.insert(text));
        self.state.flush_undo_group();
        self.on_text_mutated();
    }

    fn commit_text(&self, replaced: Option<TextRange>, text: &str) {
        self.edit_as_user(|buffer| {
            let content = buffer.text();
            let target = replaced
                .map(|range| {
                    TextRange::new(
                        content.floor_char_boundary(range.min()),
                        content.floor_char_boundary(range.max()),
                    )
                })
                .or_else(|| buffer.composition())
                .unwrap_or_else(|| buffer.selection());
            buffer.replace(target, text);
        });
        self.on_text_mutated();
    }

    fn delete_surrounding(&self, before_bytes: usize, after_bytes: usize) {
        if before_bytes == 0 && after_bytes == 0 {
            return;
        }

        self.edit_as_user(|buffer| buffer.delete_surrounding(before_bytes, after_bytes));
        self.state.set_desired_x(None);
        self.on_text_mutated();
    }

    fn copy_selection(&self) -> Option<String> {
        self.selected_text().map(|(_, text)| text)
    }

    fn cut_selection(&self) -> Option<String> {
        let (selection, text) = self.selected_text()?;
        self.edit_as_user(|buffer| buffer.delete(selection));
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
        self.on_text_mutated();
        true
    }

    fn text_stamp(&self) -> Option<FieldTextStamp> {
        Some(FieldTextStamp {
            field: self.target_node(),
            text_revision: self.state.text_revision(),
            selection: self.state.selection(),
        })
    }

    fn can_undo(&self) -> bool {
        self.state.can_undo()
    }

    fn can_redo(&self) -> bool {
        self.state.can_redo()
    }

    fn undo(&self) -> bool {
        if !self.state.can_undo() {
            return false;
        }
        self.state.undo();
        self.state.set_desired_x(None);
        self.on_text_mutated();
        true
    }

    fn redo(&self) -> bool {
        if !self.state.can_redo() {
            return false;
        }
        self.state.redo();
        self.state.set_desired_x(None);
        self.on_text_mutated();
        true
    }

    fn set_composition(&self, text: &str, cursor: Option<(usize, usize)>) {
        if text.is_empty() && self.state.composition().is_none() {
            return;
        }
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

                let comp_range = TextRange::new(insert_pos, comp_end);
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
                buffer.set_composition(Some(TextRange::new(start, end)));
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
        let selection = TextRange::new(start, end);
        if selection != self.state.selection() {
            dismiss_text_menu();
        }
        self.state.set_selection(selection);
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
        Some(self.geometry.caret_geometry(self.state))
    }

    fn caret_rect(&self) -> Option<Rect> {
        let moved_end = self.geometry.pan.moved_end(self.state.selection());
        Some(
            self.geometry
                .caret_geometry(self.state)
                .caret_in_field(moved_end),
        )
    }

    fn window_bounds(&self) -> Option<Rect> {
        let window = self.geometry.window.get();
        (window.size.width > 0.0 && window.size.height > 0.0).then(|| window.bounds())
    }
}

#[cfg(test)]
#[path = "tests/text_field_handler_tests.rs"]
mod tests;
