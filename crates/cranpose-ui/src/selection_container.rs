//! Selecting the read-only text inside a
//! [`SelectionContainer`](crate::widgets::SelectionContainer).
//!
//! A container keeps a [`SelectionRegistrar`]. Every `Text` composed inside it
//! registers what it shows and where its content sits in the window, and draws
//! its part of the selection behind its glyphs. The container turns pointer
//! and key input into one [`TextSelection`] across those texts, in the order a
//! person reads them.

use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    ops::Range,
    rc::{Rc, Weak},
};

use cranpose_core::{MutableState, collections::map::HashMap};
use cranpose_foundation::text::{TextRange, next_grapheme_boundary, previous_grapheme_boundary};
use cranpose_ui_graphics::{
    Point, ProjectiveTransform, Rect, Size, WindowCoordinates, shared_sort,
};

pub(crate) use crate::selection_gesture::SelectionGesture;
use crate::{
    modifier::Modifier,
    text::{
        AnnotatedString, PreparedTextLayout, SharedTextStyle, TextLayoutOptions,
        layout_cache::CacheAdmission,
        measure::{SharedText, prepare_shared},
        text_frame::TextFrame,
    },
    text_menu_session::TextMenuAction,
    text_selection::{
        HandleKind, LineAffinity, SelectionAnchor, SelectionGranularity, granularity_boundaries,
    },
};

/// One end of a selection: a byte offset into one registered text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionEdge {
    /// The registered text the edge is in.
    pub selectable: u64,
    /// Byte offset into that text.
    pub offset: usize,
}

/// A selection across the texts of one container. `anchor` stays where the
/// gesture started and `focus` follows the pointer, so either may come first
/// in reading order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSelection {
    /// Where the selection started.
    pub anchor: SelectionEdge,
    /// Where the selection ends now.
    pub focus: SelectionEdge,
}

/// Where a registered text's content sits in the window: layout writes the
/// node's window transform and places the text in it, and the text's highlight the
/// size its content draws in.
#[derive(Default)]
pub(crate) struct SelectableGeometry {
    window: Rc<Cell<WindowCoordinates>>,
    content_origin: RefCell<crate::modifier::CoordinatorRect>,
    content_size: Cell<Size>,
}

impl SelectableGeometry {
    pub(crate) fn window_sink(&self) -> Rc<Cell<WindowCoordinates>> {
        Rc::clone(&self.window)
    }

    pub(crate) fn set_content_origin(&self, origin: crate::modifier::CoordinatorRect) {
        *self.content_origin.borrow_mut() = origin;
    }

    pub(crate) fn set_content_size(&self, size: Size) {
        self.content_size.set(size);
    }

    fn rect(&self) -> Rect {
        let offset = self.content_origin.borrow().origin();
        let size = self.content_size.get();
        self.window
            .get()
            .local_to_window
            .bounds_for_rect(Rect::from_origin_size(offset, size))
    }

    pub(crate) fn content_to_window(&self) -> ProjectiveTransform {
        let offset = self.content_origin.borrow().origin();
        ProjectiveTransform::translation(offset.x, offset.y).then(self.window.get().local_to_window)
    }

    pub(crate) fn shows_window_point(&self, at: Point) -> bool {
        crate::text_field_handle_controller::window_coordinates_show_point(self.window.get(), at)
    }
}

#[derive(Clone)]
pub(crate) struct SelectableHandleEdge {
    pub(crate) local_tip: Point,
    pub(crate) line_height: f32,
    pub(crate) geometry: Rc<SelectableGeometry>,
}

impl SelectableHandleEdge {
    pub(crate) fn window_tip(&self) -> Point {
        self.geometry.content_to_window().map_point(self.local_tip)
    }
}

struct Selectable {
    key: u64,
    text: AnnotatedString,
    style: SharedTextStyle,
    options: TextLayoutOptions,
    geometry: Rc<SelectableGeometry>,
}

// Where a text stands in the reading order: top to bottom, then left to
// right, in the order the texts joined where their places tie.
#[derive(Clone, Copy)]
struct ReadingPlace {
    x: f32,
    y: f32,
    key: u64,
}

impl ReadingPlace {
    fn order(&self, other: &Self) -> Ordering {
        self.y
            .total_cmp(&other.y)
            .then(self.x.total_cmp(&other.x))
            .then(self.key.cmp(&other.key))
    }
}

impl Selectable {
    fn place(&self) -> ReadingPlace {
        let Rect { x, y, .. } = self.geometry.rect();
        ReadingPlace {
            x,
            y,
            key: self.key,
        }
    }

    fn len(&self) -> usize {
        self.text.text().len()
    }

    // The text laid out as the renderer draws it: as wide as its content.
    fn layout(&self) -> Rc<PreparedTextLayout> {
        let frame = TextFrame::drawn(self.geometry.content_size.get(), self.options);
        let text = SharedText {
            text: crate::text::measure::SharedTextContent::Annotated(&self.text),
            style: &self.style,
        };
        prepare_shared(&text, frame, CacheAdmission::First, None)
    }

    /// The byte offset nearest `local`, a point in the content's coordinates.
    fn offset_at(&self, local: Point) -> usize {
        self.layout().layout.offset_for_position(local.x, local.y)
    }

    fn highlight(&self, start: usize, end: usize) -> Vec<Rect> {
        let mut rects = Vec::new();
        self.layout().layout.selection_rects(start, end, &mut rects);
        rects
    }

    fn handle_edge(&self, offset: usize, affinity: LineAffinity) -> SelectableHandleEdge {
        let prepared = self.layout();
        let layout = &prepared.layout;
        let offset = offset.min(self.len());
        let raw_line = layout.line_for_offset(offset);
        let wraps_here = raw_line > 0
            && layout.line_start(raw_line) == offset
            && prepared.line_range(raw_line - 1).end == offset;
        let line = match affinity {
            LineAffinity::Upstream if wraps_here => raw_line - 1,
            LineAffinity::Upstream | LineAffinity::Downstream => raw_line,
        };
        let x = layout.horizontal_position_on_line(line, offset);
        let top = layout.line_top(line);
        let bottom = layout.line_bottom(line);
        SelectableHandleEdge {
            local_tip: Point::new(x, bottom),
            line_height: (bottom - top).max(1.0),
            geometry: Rc::clone(&self.geometry),
        }
    }
}

type SelectableTextBuilder = fn(
    SelectionRegistrar,
    Modifier,
    AnnotatedString,
    SharedTextStyle,
    TextLayoutOptions,
) -> Modifier;

pub(crate) struct RegistrarInner {
    next_key: Cell<u64>,
    selectables: RefCell<HashMap<u64, Selectable>>,
    selection: MutableState<Option<TextSelection>>,
    gesture: RefCell<Weak<SelectionGesture>>,
    attach_text: SelectableTextBuilder,
}

impl RegistrarInner {
    fn dismiss(&self) {
        let gesture = self.gesture.borrow().upgrade();
        if let Some(gesture) = gesture {
            gesture.deactivate();
        } else {
            self.selection.set(None);
        }
    }
}

// The container with the selected text of the window, and the selection. A
// container that left the composition has none: a gesture may outlive it.
pub(crate) fn active_selection() -> Option<(Rc<RegistrarInner>, TextSelection)> {
    let active = crate::thread_state::with(|state| state.active_selection.borrow().upgrade())?;
    let selection = active.selection.try_get_non_reactive()??;
    Some((active, selection))
}

pub(crate) fn clear_active_selection() {
    let previous = crate::thread_state::with(|state| state.active_selection.take().upgrade());
    if let Some(previous) = previous {
        previous.dismiss();
    }
}

/// The texts of one [`SelectionContainer`](crate::widgets::SelectionContainer)
/// and the selection across them.
#[derive(Clone)]
pub struct SelectionRegistrar {
    inner: Rc<RegistrarInner>,
}

impl PartialEq for SelectionRegistrar {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

impl SelectionRegistrar {
    pub(crate) fn new(selection: MutableState<Option<TextSelection>>) -> Self {
        Self {
            inner: Rc::new(RegistrarInner {
                next_key: Cell::new(1),
                selectables: RefCell::default(),
                selection,
                gesture: RefCell::default(),
                attach_text: crate::widgets::selection_container::selectable_text,
            }),
        }
    }

    pub(crate) fn attach_text(
        self,
        modifier: Modifier,
        text: AnnotatedString,
        style: SharedTextStyle,
        options: TextLayoutOptions,
    ) -> Modifier {
        (self.inner.attach_text)(self, modifier, text, style, options)
    }

    /// A key for a text joining the container.
    pub(crate) fn subscribe(&self) -> u64 {
        let key = self.inner.next_key.get();
        self.inner.next_key.set(key + 1);
        key
    }

    /// What the text under `key` shows and where it draws.
    pub(crate) fn update(
        &self,
        key: u64,
        text: AnnotatedString,
        style: SharedTextStyle,
        options: TextLayoutOptions,
        geometry: Rc<SelectableGeometry>,
    ) {
        let entry = Selectable {
            key,
            text,
            style,
            options,
            geometry,
        };
        let replaced = self.inner.selectables.borrow_mut().insert(key, entry);
        drop(replaced);
    }

    /// The text under `key` left the container; a selection with an end in it
    /// goes with it.
    pub(crate) fn unsubscribe(&self, key: u64) {
        let left = self.inner.selectables.borrow_mut().remove(&key);
        drop(left);
        let touched = self
            .inner
            .selection
            .get_non_reactive()
            .is_some_and(|selection| {
                selection.anchor.selectable == key || selection.focus.selectable == key
            });
        if touched {
            self.inner.selection.set(None);
        }
    }

    /// The current selection. Reading it subscribes the reader.
    pub fn selection(&self) -> Option<TextSelection> {
        self.inner.selection.get()
    }

    pub(crate) fn selection_non_reactive(&self) -> Option<TextSelection> {
        self.inner.selection.get_non_reactive()
    }

    pub(crate) fn set_selection(&self, selection: Option<TextSelection>) {
        self.inner.selection.set(selection);
    }

    pub(crate) fn is_active(&self) -> bool {
        crate::thread_state::with(|state| {
            state
                .active_selection
                .borrow()
                .upgrade()
                .is_some_and(|held| Rc::ptr_eq(&held, &self.inner))
        })
    }

    pub(crate) fn has_selectable(&self, key: u64) -> bool {
        self.inner.selectables.borrow().contains_key(&key)
    }

    pub(crate) fn handle_edges(&self) -> Option<(SelectableHandleEdge, SelectableHandleEdge)> {
        let selection = self.selection()?;
        if selection.anchor == selection.focus {
            return None;
        }
        let (first, last) = self.ordered(selection)?;
        let start = self.with_selectable(first.selectable, |held| {
            held.handle_edge(first.offset, LineAffinity::Downstream)
        })?;
        let end = self.with_selectable(last.selectable, |held| {
            held.handle_edge(last.offset, LineAffinity::Upstream)
        })?;
        Some((start, end))
    }

    pub(crate) fn live_handle_edge(&self, kind: HandleKind) -> Option<SelectableHandleEdge> {
        let selection = self.selection_non_reactive()?;
        if selection.anchor == selection.focus {
            return None;
        }
        let (first, last) = self.ordered(selection)?;
        let (edge, affinity) = match kind {
            HandleKind::SelectionStart => (first, LineAffinity::Downstream),
            HandleKind::SelectionEnd | HandleKind::Cursor => (last, LineAffinity::Upstream),
        };
        self.with_selectable(edge.selectable, |held| {
            held.handle_edge(edge.offset, affinity)
        })
    }

    pub(crate) fn drag_handle(&self, kind: HandleKind, window_pos: Point) {
        let Some(current) = self.selection_non_reactive() else {
            return;
        };
        let Some((first, last)) = self.ordered(current) else {
            return;
        };
        let Some(dragged) = self.edge_at(window_pos) else {
            return;
        };
        let next = match kind {
            HandleKind::SelectionStart => {
                let start = if self.edge_order(dragged, last).is_some_and(Ordering::is_lt) {
                    dragged
                } else {
                    self.step_edge_backward(last).unwrap_or(first)
                };
                TextSelection {
                    anchor: start,
                    focus: last,
                }
            }
            HandleKind::SelectionEnd | HandleKind::Cursor => {
                let end = if self.edge_order(dragged, first).is_some_and(Ordering::is_gt) {
                    dragged
                } else {
                    self.step_edge_forward(first).unwrap_or(last)
                };
                TextSelection {
                    anchor: first,
                    focus: end,
                }
            }
        };
        self.set_selection(Some(next));
        crate::request_render_invalidation();
    }

    fn step_edge_backward(&self, edge: SelectionEdge) -> Option<SelectionEdge> {
        if edge.offset > 0 {
            let offset = self.with_selectable(edge.selectable, |held| {
                previous_grapheme_boundary(held.text.text(), edge.offset)
            })?;
            return Some(SelectionEdge {
                selectable: edge.selectable,
                offset,
            });
        }
        let order = self.reading_order();
        let pos = order.iter().position(|&key| key == edge.selectable)?;
        for &prev_key in order.get(..pos)?.iter().rev() {
            let len = self.with_selectable(prev_key, Selectable::len).unwrap_or(0);
            if len > 0 {
                let offset = self.with_selectable(prev_key, |held| {
                    previous_grapheme_boundary(held.text.text(), len)
                })?;
                return Some(SelectionEdge {
                    selectable: prev_key,
                    offset,
                });
            }
        }
        None
    }

    fn step_edge_forward(&self, edge: SelectionEdge) -> Option<SelectionEdge> {
        let len = self.with_selectable(edge.selectable, Selectable::len)?;
        if edge.offset < len {
            let offset = self.with_selectable(edge.selectable, |held| {
                next_grapheme_boundary(held.text.text(), edge.offset)
            })?;
            return Some(SelectionEdge {
                selectable: edge.selectable,
                offset,
            });
        }
        let order = self.reading_order();
        let pos = order.iter().position(|&key| key == edge.selectable)?;
        for &next_key in order.get(pos + 1..)? {
            let next_len = self.with_selectable(next_key, Selectable::len).unwrap_or(0);
            if next_len > 0 {
                let offset = self.with_selectable(next_key, |held| {
                    next_grapheme_boundary(held.text.text(), 0)
                })?;
                return Some(SelectionEdge {
                    selectable: next_key,
                    offset,
                });
            }
        }
        None
    }

    /// Keys in reading order.
    fn reading_order(&self) -> Vec<u64> {
        let selectables = self.inner.selectables.borrow();
        let mut order: Vec<ReadingPlace> = selectables.values().map(Selectable::place).collect();
        shared_sort::sort_by(&mut order, ReadingPlace::order);
        order.into_iter().map(|place| place.key).collect()
    }

    fn with_selectable<R>(&self, key: u64, read: impl FnOnce(&Selectable) -> R) -> Option<R> {
        self.inner.selectables.borrow().get(&key).map(read)
    }

    /// The edge a pointer at window point `point` selects to: inside a text,
    /// the offset under it; beside the texts of a row, the nearest of them;
    /// between rows, the start of the next text; past every text, the end of
    /// the last.
    pub(crate) fn edge_at(&self, point: Point) -> Option<SelectionEdge> {
        let order = self.reading_order();
        let selectables = self.inner.selectables.borrow();
        let row: Vec<&Selectable> = order
            .iter()
            .filter_map(|key| selectables.get(key))
            .filter(|held| {
                let rect = held.geometry.rect();
                point.y >= rect.y && point.y <= rect.y + rect.height
            })
            .collect();
        let horizontal_gap = |held: &&Selectable| {
            let rect = held.geometry.rect();
            (rect.x - point.x)
                .max(point.x - (rect.x + rect.width))
                .max(0.0)
        };
        if let Some(held) = row
            .iter()
            .min_by(|a, b| horizontal_gap(a).total_cmp(&horizontal_gap(b)))
        {
            let local = held
                .geometry
                .content_to_window()
                .inverse()?
                .map_point(point);
            return Some(SelectionEdge {
                selectable: held.key,
                offset: held.offset_at(local),
            });
        }
        let next = order
            .iter()
            .filter_map(|key| selectables.get(key))
            .find(|held| point.y < held.geometry.rect().y);
        if let Some(held) = next {
            return Some(SelectionEdge {
                selectable: held.key,
                offset: 0,
            });
        }
        order
            .last()
            .and_then(|key| selectables.get(key))
            .map(|held| SelectionEdge {
                selectable: held.key,
                offset: held.len(),
            })
    }

    // The place of the text under `key`, without the order of the others:
    // every text asks for its part of the selection in each frame of a drag.
    fn place(&self, key: u64) -> Option<ReadingPlace> {
        self.with_selectable(key, Selectable::place)
    }

    // How two edges stand in reading order.
    fn edge_order(&self, edge: SelectionEdge, other: SelectionEdge) -> Option<Ordering> {
        let (place, other_place) = (self.place(edge.selectable)?, self.place(other.selectable)?);
        Some(
            place
                .order(&other_place)
                .then(edge.offset.cmp(&other.offset)),
        )
    }

    /// The selection's two edges in reading order.
    fn ordered(&self, selection: TextSelection) -> Option<(SelectionEdge, SelectionEdge)> {
        let TextSelection { anchor, focus } = selection;
        Some(if self.edge_order(anchor, focus)?.is_le() {
            (anchor, focus)
        } else {
            (focus, anchor)
        })
    }

    /// The bytes of the text under `key` that `selection` covers.
    fn covered(&self, selection: TextSelection, key: u64) -> Option<Range<usize>> {
        let (first, last) = self.ordered(selection)?;
        let (at, from, to) = (
            self.place(key)?,
            self.place(first.selectable)?,
            self.place(last.selectable)?,
        );
        if at.order(&from).is_lt() || at.order(&to).is_gt() {
            return None;
        }
        let len = self.with_selectable(key, Selectable::len)?;
        let start = if key == first.selectable {
            first.offset
        } else {
            0
        };
        let end = if key == last.selectable {
            last.offset
        } else {
            len
        };
        (start < end).then_some(start..end.min(len))
    }

    /// The highlight the text under `key` draws for the current selection, in
    /// its content's coordinates. Reading it subscribes the reader.
    pub(crate) fn highlight(&self, key: u64) -> Vec<Rect> {
        let Some(selection) = self.selection() else {
            return Vec::new();
        };
        let Some(range) = self.covered(selection, key) else {
            return Vec::new();
        };
        self.with_selectable(key, |held| held.highlight(range.start, range.end))
            .unwrap_or_default()
    }

    /// The window rectangle of the selection's first highlighted line, where a
    /// menu for it belongs.
    pub(crate) fn first_highlight_in_window(&self) -> Option<Rect> {
        let selection = self.inner.selection.get_non_reactive()?;
        let (first, _) = self.ordered(selection)?;
        let range = self.covered(selection, first.selectable)?;
        self.with_selectable(first.selectable, |held| {
            let transform = held.geometry.content_to_window();
            held.highlight(range.start, range.end)
                .first()
                .map(|line| transform.bounds_for_rect(*line))
        })
        .flatten()
    }

    /// Every text of the container in reading order, joined by line breaks:
    /// the string whose ranges [`select`](Self::select) takes.
    pub fn text(&self) -> String {
        let order = self.reading_order();
        let selectables = self.inner.selectables.borrow();
        let mut text = String::new();
        for (index, key) in order.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            if let Some(held) = selectables.get(key) {
                text.push_str(held.text.text());
            }
        }
        text
    }

    /// Selects `range` of [`text`](Self::text), as a person's drag would:
    /// the selection starts at `range.start` and ends at `range.end`, so a
    /// range whose start is past its end selects backward. The selection
    /// becomes the one copy takes, which clears the selection of any other
    /// container. An offset past the end selects to the end, an offset
    /// inside a character moves to the character's start, and an offset on
    /// the line break between two texts lands at the end of the first.
    pub fn select(&self, range: TextRange) {
        let order = self.reading_order();
        let edge = |offset| self.edge_for(&order, offset);
        let (Some(anchor), Some(focus)) = (edge(range.start), edge(range.end)) else {
            return;
        };
        self.activate();
        self.set_selection(Some(TextSelection { anchor, focus }));
    }

    // The edge at byte `offset` of `text()`, whose texts come in `order`.
    fn edge_for(&self, order: &[u64], offset: usize) -> Option<SelectionEdge> {
        let selectables = self.inner.selectables.borrow();
        let mut rest = offset;
        let mut last = None;
        for key in order {
            let Some(held) = selectables.get(key) else {
                continue;
            };
            let text = held.text.text();
            if rest <= text.len() {
                return Some(SelectionEdge {
                    selectable: *key,
                    offset: text.floor_char_boundary(rest),
                });
            }
            rest -= text.len() + 1;
            last = Some(SelectionEdge {
                selectable: *key,
                offset: text.len(),
            });
        }
        last
    }

    // Makes this container the one a copy acts on, clearing the selection of
    // the container that held it before.
    pub(crate) fn activate(&self) {
        crate::selection_press::hold_container_selection();
        let previous = crate::thread_state::with(|state| {
            state
                .active_selection
                .replace(Rc::downgrade(&self.inner))
                .upgrade()
        });
        if let Some(previous) = previous
            && !Rc::ptr_eq(&previous, &self.inner)
        {
            previous.dismiss();
        }
    }

    pub(crate) fn owns_release(&self) -> bool {
        self.inner
            .gesture
            .borrow()
            .upgrade()
            .is_some_and(|g| g.owns_release())
    }

    pub(crate) fn bind_gesture(&self, gesture: &Rc<SelectionGesture>) {
        self.inner.gesture.replace(Rc::downgrade(gesture));
    }

    /// What is selected, the texts joined by line breaks in reading order.
    pub fn selected_text(&self) -> String {
        let Some(selection) = self.inner.selection.get_non_reactive() else {
            return String::new();
        };
        self.reading_order()
            .into_iter()
            .filter_map(|key| {
                let range = self.covered(selection, key)?;
                self.with_selectable(key, |held| held.text.text()[range].to_string())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn covers_text(&self, selection: TextSelection) -> bool {
        self.reading_order()
            .into_iter()
            .any(|key| self.covered(selection, key).is_some())
    }

    /// Selects every registered text from the first to the last.
    pub(crate) fn select_all(&self) {
        if let Some(everything) = self.everything() {
            self.set_selection(Some(everything));
        }
    }

    // The selection of every registered text.
    fn everything(&self) -> Option<TextSelection> {
        let order = self.reading_order();
        let (first, last) = (*order.first()?, *order.last()?);
        Some(TextSelection {
            anchor: SelectionEdge {
                selectable: first,
                offset: 0,
            },
            focus: SelectionEdge {
                selectable: last,
                offset: self.with_selectable(last, Selectable::len)?,
            },
        })
    }

    // Whether the selection leaves out a part of the texts.
    pub(crate) fn leaves_out(&self) -> bool {
        let selected = self
            .selection()
            .and_then(|selection| self.ordered(selection));
        self.everything().and_then(|all| self.ordered(all)) != selected
    }

    pub(crate) fn holds(&self, edge: SelectionEdge) -> bool {
        self.inner
            .selection
            .get_non_reactive()
            .and_then(|selection| self.covered(selection, edge.selectable))
            .is_some_and(|range| range.start <= edge.offset && edge.offset <= range.end)
    }

    pub(crate) fn unit_at(
        &self,
        edge: SelectionEdge,
        granularity: SelectionGranularity,
    ) -> Option<Unit> {
        self.with_selectable(edge.selectable, |held| Unit {
            selectable: edge.selectable,
            anchor: SelectionAnchor::at(held.text.text(), edge.offset, granularity),
        })
    }

    pub(crate) fn dragged(&self, unit: Unit, edge: SelectionEdge) -> Option<TextSelection> {
        let granularity = unit.anchor.granularity;
        if edge.selectable == unit.selectable {
            let range = self.with_selectable(edge.selectable, |held| {
                unit.anchor.dragged_to(held.text.text(), edge.offset)
            })?;
            return Some(TextSelection {
                anchor: SelectionEdge {
                    selectable: edge.selectable,
                    offset: range.start,
                },
                focus: SelectionEdge {
                    selectable: edge.selectable,
                    offset: range.end,
                },
            });
        }
        let (unit_start, unit_end) = self.with_selectable(edge.selectable, |held| {
            granularity_boundaries(held.text.text(), edge.offset, granularity)
        })?;
        let pressed_start = SelectionEdge {
            selectable: unit.selectable,
            offset: unit.anchor.start,
        };
        let forward = self
            .ordered(TextSelection {
                anchor: pressed_start,
                focus: edge,
            })
            .is_some_and(|(first, _)| first == pressed_start);
        Some(if forward {
            TextSelection {
                anchor: pressed_start,
                focus: SelectionEdge {
                    selectable: edge.selectable,
                    offset: unit_end,
                },
            }
        } else {
            TextSelection {
                anchor: SelectionEdge {
                    selectable: unit.selectable,
                    offset: unit.anchor.end,
                },
                focus: SelectionEdge {
                    selectable: edge.selectable,
                    offset: unit_start,
                },
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Unit {
    pub(crate) selectable: u64,
    pub(crate) anchor: SelectionAnchor,
}

impl Unit {
    pub(crate) fn selection(self) -> TextSelection {
        TextSelection {
            anchor: SelectionEdge {
                selectable: self.selectable,
                offset: self.anchor.start,
            },
            focus: SelectionEdge {
                selectable: self.selectable,
                offset: self.anchor.end,
            },
        }
    }
}

/// What an edit menu can do with the
/// [`SelectionContainer`](crate::widgets::SelectionContainer) in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveSelectionState {
    /// Whether any of its text is selected.
    pub has_selection: bool,
    /// Whether some of its text is not selected.
    pub can_select_all: bool,
}

/// What an edit menu can do with the container in use, or `None` when the
/// window has none.
pub fn active_selection_state() -> Option<ActiveSelectionState> {
    let inner = crate::thread_state::with(|state| state.active_selection.borrow().upgrade())?;
    let selection = inner.selection.try_get_non_reactive()?;
    let registrar = SelectionRegistrar { inner };
    Some(ActiveSelectionState {
        has_selection: selection.is_some_and(|selection| registrar.covers_text(selection)),
        can_select_all: registrar.leaves_out(),
    })
}

/// The selection of the container in use, or `None` when nothing is selected.
/// It costs no walk over the texts, so a caller can ask after each event.
pub fn active_text_selection() -> Option<TextSelection> {
    active_selection().map(|(_, selection)| selection)
}

/// The selected text of the container in use, or `None` when it is empty.
pub fn copy_active_selection() -> Option<String> {
    let (inner, _) = active_selection()?;
    let text = SelectionRegistrar { inner }.selected_text();
    (!text.is_empty()).then_some(text)
}

pub(crate) fn dispatch_active_selection_action(action: TextMenuAction) -> bool {
    let active = crate::thread_state::with(|state| state.active_selection.borrow().upgrade());
    let Some(inner) = active else {
        return false;
    };
    let registrar = SelectionRegistrar { inner };
    match action {
        TextMenuAction::Copy => {
            let text = registrar.selected_text();
            if text.is_empty() {
                return false;
            }
            crate::clipboard_session::clipboard_write_text(&text);
            true
        }
        TextMenuAction::SelectAll => {
            registrar.select_all();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "tests/selection_container_tests.rs"]
mod tests;
