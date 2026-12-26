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
    ops::Range,
    rc::Rc,
};

use cranpose_core::MutableState;
use cranpose_foundation::text::TextRange;
use cranpose_ui_graphics::{
    Point, ProjectiveTransform, Rect, Size, WindowCoordinates, shared_sort,
};

use crate::{
    tap_counter::TapCounter,
    text::{
        AnnotatedString, PreparedTextLayout, SharedTextStyle, TextLayoutOptions,
        layout_cache::CacheAdmission,
        measure::{SharedText, prepare_shared},
        text_frame::TextFrame,
    },
    text_selection::{
        SelectionAnchor, SelectionGranularity, granularity_boundaries, tap_selection_granularity,
    },
    widgets::text_selection_menu::MenuPlace,
};

/// Hold before a resting touch selects the word under it.
const LONG_PRESS_MS: u64 = 500;
/// Travel before the hold ends that makes a touch a scroll rather than a
/// long press.
const LONG_PRESS_SLOP: f32 = 12.0;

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

    fn content_to_window(&self) -> ProjectiveTransform {
        let offset = self.content_origin.borrow().origin();
        ProjectiveTransform::translation(offset.x, offset.y).then(self.window.get().local_to_window)
    }
}

struct Selectable {
    key: u64,
    text: AnnotatedString,
    style: SharedTextStyle,
    options: TextLayoutOptions,
    geometry: Rc<SelectableGeometry>,
}

impl Selectable {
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

    /// The highlight for bytes `start..end`, a rectangle per visual line, in
    /// the content's coordinates.
    fn highlight(&self, start: usize, end: usize) -> Vec<Rect> {
        let mut rects = Vec::new();
        self.layout().layout.selection_rects(start, end, &mut rects);
        rects
    }
}

type SelectableTextBuilder = fn(
    SelectionRegistrar,
    AnnotatedString,
    SharedTextStyle,
    TextLayoutOptions,
) -> crate::modifier::Modifier;

pub(crate) struct RegistrarInner {
    next_key: Cell<u64>,
    selectables: RefCell<Vec<Selectable>>,
    selection: MutableState<Option<TextSelection>>,
    attach_text: SelectableTextBuilder,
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
                selectables: RefCell::new(Vec::new()),
                selection,
                attach_text: crate::widgets::selection_container::selectable_text,
            }),
        }
    }

    pub(crate) fn attach_text(
        self,
        text: AnnotatedString,
        style: SharedTextStyle,
        options: TextLayoutOptions,
    ) -> crate::modifier::Modifier {
        (self.inner.attach_text)(self, text, style, options)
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
        let mut selectables = self.inner.selectables.borrow_mut();
        match selectables.iter_mut().find(|held| held.key == key) {
            Some(held) => *held = entry,
            None => selectables.push(entry),
        }
    }

    /// The text under `key` left the container; a selection with an end in it
    /// goes with it.
    pub(crate) fn unsubscribe(&self, key: u64) {
        self.inner
            .selectables
            .borrow_mut()
            .retain(|held| held.key != key);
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

    pub(crate) fn set_selection(&self, selection: Option<TextSelection>) {
        self.inner.selection.set(selection);
    }

    /// Keys in reading order: top to bottom, then left to right, in the order
    /// the texts joined where their places tie.
    fn reading_order(&self) -> Vec<u64> {
        let selectables = self.inner.selectables.borrow();
        let mut order: Vec<(u64, Rect)> = selectables
            .iter()
            .map(|held| (held.key, held.geometry.rect()))
            .collect();
        shared_sort::sort_by(&mut order, |(_, a), (_, b)| {
            a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x))
        });
        order.into_iter().map(|(key, _)| key).collect()
    }

    fn with_selectable<R>(&self, key: u64, read: impl FnOnce(&Selectable) -> R) -> Option<R> {
        self.inner
            .selectables
            .borrow()
            .iter()
            .find(|held| held.key == key)
            .map(read)
    }

    /// The edge a pointer at window point `point` selects to: inside a text,
    /// the offset under it; beside the texts of a row, the nearest of them;
    /// between rows, the start of the next text; past every text, the end of
    /// the last.
    pub(crate) fn edge_at(&self, point: Point) -> Option<SelectionEdge> {
        let order = self.reading_order();
        let selectables = self.inner.selectables.borrow();
        let find = |key: u64| selectables.iter().find(|held| held.key == key);
        let row: Vec<&Selectable> = order
            .iter()
            .filter_map(|key| find(*key))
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
            .filter_map(|key| find(*key))
            .find(|held| point.y < held.geometry.rect().y);
        if let Some(held) = next {
            return Some(SelectionEdge {
                selectable: held.key,
                offset: 0,
            });
        }
        order
            .last()
            .and_then(|key| find(*key))
            .map(|held| SelectionEdge {
                selectable: held.key,
                offset: held.len(),
            })
    }

    /// The selection's two edges in reading order.
    fn ordered(&self, selection: TextSelection) -> Option<(SelectionEdge, SelectionEdge)> {
        let order = self.reading_order();
        let rank = |edge: SelectionEdge| {
            order
                .iter()
                .position(|key| *key == edge.selectable)
                .map(|index| (index, edge.offset))
        };
        let (anchor, focus) = (rank(selection.anchor)?, rank(selection.focus)?);
        Some(if anchor <= focus {
            (selection.anchor, selection.focus)
        } else {
            (selection.focus, selection.anchor)
        })
    }

    /// The bytes of the text under `key` that `selection` covers.
    fn covered(&self, selection: TextSelection, key: u64) -> Option<Range<usize>> {
        let (first, last) = self.ordered(selection)?;
        let order = self.reading_order();
        let index = |key: u64| order.iter().position(|held| *held == key);
        let (at, from, to) = (
            index(key)?,
            index(first.selectable)?,
            index(last.selectable)?,
        );
        if at < from || at > to {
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
            if let Some(held) = selectables.iter().find(|held| held.key == *key) {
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
            let Some(held) = selectables.iter().find(|held| held.key == *key) else {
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
    fn activate(&self) {
        crate::thread_state::with(|state| {
            let active = &state.active_selection;
            let previous = active.borrow().upgrade();
            if let Some(previous) = previous
                && !Rc::ptr_eq(&previous, &self.inner)
            {
                previous.selection.set(None);
            }
            *active.borrow_mut() = Rc::downgrade(&self.inner);
        });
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

    // Whether the selection holds `edge`.
    fn holds(&self, edge: SelectionEdge) -> bool {
        self.inner
            .selection
            .get_non_reactive()
            .and_then(|selection| self.covered(selection, edge.selectable))
            .is_some_and(|range| range.start <= edge.offset && edge.offset <= range.end)
    }

    /// The unit under `edge` that `granularity` selects.
    fn unit_at(&self, edge: SelectionEdge, granularity: SelectionGranularity) -> Option<Unit> {
        self.with_selectable(edge.selectable, |held| Unit {
            selectable: edge.selectable,
            anchor: SelectionAnchor::at(held.text.text(), edge.offset, granularity),
        })
    }

    /// The selection a drag from the pressed `unit` to `edge` makes: the
    /// pressed unit together with the unit under `edge`, anchored at the far
    /// side of the pressed unit.
    fn dragged(&self, unit: Unit, edge: SelectionEdge) -> Option<TextSelection> {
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

/// What a press selected in one text, grown by a drag in the same unit.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Unit {
    selectable: u64,
    anchor: SelectionAnchor,
}

impl Unit {
    fn selection(self) -> TextSelection {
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

/// A pointer held down on the container.
#[derive(Clone, Copy)]
struct Press {
    start: Point,
    touch: bool,
    /// The unit the press selected, once it selects: at once for a mouse,
    /// after the hold for a touch.
    unit: Option<Unit>,
    /// A touch that moved before its hold ended: the finger is scrolling.
    released_to_scroll: bool,
}

/// Turns a container's pointer input into its selection.
pub(crate) struct SelectionGesture {
    registrar: SelectionRegistrar,
    press: Cell<Option<Press>>,
    taps: TapCounter,
    frame_clock: cranpose_core::internal::FrameClock,
    long_press: RefCell<Option<cranpose_core::internal::FrameCallbackRegistration>>,
    long_press_start: Cell<Option<u64>>,
    // Where the menu is open.
    menu: MutableState<Option<MenuPlace>>,
    // The container's own frame in the window, the frame the texts'
    // geometry is in.
    window: Rc<Cell<WindowCoordinates>>,
}

impl SelectionGesture {
    pub(crate) fn new(
        registrar: SelectionRegistrar,
        frame_clock: cranpose_core::internal::FrameClock,
        menu: MutableState<Option<MenuPlace>>,
    ) -> Self {
        Self {
            registrar,
            press: Cell::new(None),
            taps: TapCounter::default(),
            frame_clock,
            long_press: RefCell::new(None),
            long_press_start: Cell::new(None),
            menu,
            window: Rc::default(),
        }
    }

    // Where the container publishes its frame in the window.
    pub(crate) fn window_sink(&self) -> Rc<Cell<WindowCoordinates>> {
        Rc::clone(&self.window)
    }

    // The pointer in the frame the texts' geometry is in. On a mesh surface
    // the window point under the pointer is not the laid-out point of the
    // words shown there; the event's local position followed the mesh to
    // them.
    fn window_point(&self, event: &crate::PointerEvent) -> Point {
        self.window.get().local_to_window.map_point(event.position)
    }

    fn is_active(&self) -> bool {
        crate::thread_state::with(|state| {
            state
                .active_selection
                .borrow()
                .upgrade()
                .is_some_and(|held| Rc::ptr_eq(&held, &self.registrar.inner))
        })
    }

    // Takes the keys and the focus and closes the menu for a new selection.
    fn begin(&self) {
        self.registrar.activate();
        crate::text_field_focus::clear_focus();
        self.menu.set(None);
    }

    pub(crate) fn on_down(self: &Rc<Self>, event: &crate::PointerEvent) {
        let touch = event.source.is_touch_like();
        let point = self.window_point(event);
        let mut press = Press {
            start: point,
            touch,
            unit: None,
            released_to_scroll: false,
        };
        if touch {
            self.press.set(Some(press));
            self.arm_long_press();
            return;
        }
        self.begin();
        let uptime = event.uptime();
        let count = self.taps.count_at(uptime, point);
        self.taps.record(uptime, point, count);
        let granularity = tap_selection_granularity(count);
        press.unit = self
            .registrar
            .edge_at(point)
            .and_then(|edge| self.registrar.unit_at(edge, granularity));
        let selection = press
            .unit
            .filter(|unit| unit.anchor.start < unit.anchor.end)
            .map(Unit::selection);
        self.registrar.set_selection(selection);
        self.press.set(Some(press));
    }

    /// Grows the selection with the pointer. Says whether the move belongs to
    /// the selection, so the container can keep it from scrolling.
    pub(crate) fn on_move(&self, event: &crate::PointerEvent) -> bool {
        let Some(mut press) = self.press.get() else {
            return false;
        };
        let point = self.window_point(event);
        let Some(unit) = press.unit else {
            if press.touch && !press.released_to_scroll {
                let moved = (point.x - press.start.x)
                    .abs()
                    .max((point.y - press.start.y).abs());
                if moved > LONG_PRESS_SLOP {
                    press.released_to_scroll = true;
                    self.press.set(Some(press));
                    self.cancel_long_press();
                }
            }
            return false;
        };
        if let Some(selection) = self
            .registrar
            .edge_at(point)
            .and_then(|edge| self.registrar.dragged(unit, edge))
        {
            self.registrar.set_selection(Some(selection));
        }
        true
    }

    pub(crate) fn on_up(&self) {
        self.cancel_long_press();
        let Some(press) = self.press.take() else {
            return;
        };
        if press.touch && press.unit.is_none() {
            // The tap of a finger ends the selection. The drag of one scrolls.
            if !press.released_to_scroll {
                self.begin();
                self.registrar.set_selection(None);
            }
            return;
        }
        let selected = self
            .registrar
            .selection()
            .is_some_and(|selection| selection.anchor != selection.focus);
        if press.touch && selected {
            self.menu.set(Some(MenuPlace::Text));
        }
    }

    pub(crate) fn on_cancel(&self) {
        self.cancel_long_press();
        self.press.set(None);
    }

    // Opens the menu where `event` clicked. On macOS the click selects the word
    // under it, unless the selection holds it.
    pub(crate) fn on_secondary_click(&self, event: &crate::PointerEvent) {
        self.begin();
        if cfg!(target_os = "macos")
            && let Some(edge) = self.registrar.edge_at(self.window_point(event))
            && !self.registrar.holds(edge)
        {
            let word = self.registrar.unit_at(edge, SelectionGranularity::Word);
            self.registrar.set_selection(word.map(Unit::selection));
        }
        if crate::text_field_focus::request_native_text_context_menu(
            crate::text_field_focus::TextContextMenuKind::ReadOnlySelection,
            event.global_position,
        ) {
            self.menu.set(None);
            return;
        }
        self.menu.set(Some(MenuPlace::Click(event.global_position)));
    }

    fn arm_long_press(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let registration = self.frame_clock.with_frame_nanos(move |now| {
            if let Some(gesture) = weak.upgrade() {
                gesture.long_press_tick(now);
            }
        });
        *self.long_press.borrow_mut() = Some(registration);
        crate::request_render_invalidation();
    }

    fn cancel_long_press(&self) {
        self.long_press.borrow_mut().take();
        self.long_press_start.set(None);
    }

    fn long_press_tick(self: Rc<Self>, now: u64) {
        self.long_press.borrow_mut().take();
        let Some(mut press) = self.press.get() else {
            return;
        };
        if press.released_to_scroll || press.unit.is_some() {
            return;
        }
        let start = self.long_press_start.get().unwrap_or(now);
        self.long_press_start.set(Some(start));
        if now.saturating_sub(start) < LONG_PRESS_MS * 1_000_000 {
            self.arm_long_press();
            return;
        }
        self.begin();
        press.unit = self
            .registrar
            .edge_at(press.start)
            .and_then(|edge| self.registrar.unit_at(edge, SelectionGranularity::Word));
        self.press.set(Some(press));
        self.registrar
            .set_selection(press.unit.map(Unit::selection));
        crate::request_render_invalidation();
    }

    /// Copy, select all and dismiss for the container a person last pressed.
    /// Says whether the key was one of them.
    pub(crate) fn on_key(&self, event: &crate::KeyEvent) -> bool {
        if !event.is_key_down() || !self.is_active() {
            return false;
        }
        let command = event.modifiers().command_or_ctrl();
        match event.key() {
            crate::Key::C if command => self.copy(),
            crate::Key::A if command => {
                self.registrar.select_all();
                true
            }
            crate::Key::Escape if self.registrar.selection().is_some() => {
                self.dismiss();
                true
            }
            _ => false,
        }
    }

    /// Puts the selection on the clipboard. Says whether there was one.
    pub(crate) fn copy(&self) -> bool {
        let text = self.registrar.selected_text();
        if text.is_empty() {
            return false;
        }
        crate::clipboard_session::clipboard_write_text(&text);
        true
    }

    /// Clears the selection and closes its menu.
    pub(crate) fn dismiss(&self) {
        self.registrar.set_selection(None);
        self.close_menu();
    }

    pub(crate) fn close_menu(&self) {
        self.menu.set(None);
    }
}

/// Snapshot of the currently active [`SelectionContainer`](crate::widgets::SelectionContainer)'s
/// selection state, used by desktop edit menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveSelectionState {
    /// Whether a non-empty text range is currently selected.
    pub has_selection: bool,
    /// Whether the container has text that is not yet selected.
    pub can_select_all: bool,
}

fn active_registrar() -> Option<SelectionRegistrar> {
    crate::thread_state::with(|state| {
        state
            .active_selection
            .borrow()
            .upgrade()
            .map(|inner| SelectionRegistrar { inner })
    })
}

/// Returns the active [`SelectionContainer`](crate::widgets::SelectionContainer)'s
/// selection state, if one is active and still holds selectable texts.
pub fn active_selection_state() -> Option<ActiveSelectionState> {
    let registrar = active_registrar()?;
    if registrar.inner.selectables.borrow().is_empty() {
        return None;
    }
    let has_selection = registrar
        .inner
        .selection
        .get_non_reactive()
        .is_some_and(|selection| selection.anchor != selection.focus);
    let can_select_all = registrar.leaves_out();
    Some(ActiveSelectionState {
        has_selection,
        can_select_all,
    })
}

/// Returns the active [`SelectionContainer`](crate::widgets::SelectionContainer)'s
/// selected text, or `None` when nothing is selected.
pub fn copy_active_selection() -> Option<String> {
    let registrar = active_registrar()?;
    let text = registrar.selected_text();
    (!text.is_empty()).then_some(text)
}

/// Selects all text in the active [`SelectionContainer`](crate::widgets::SelectionContainer).
/// Returns `true` when an active container took the command.
pub fn select_all_active_selection() -> bool {
    let Some(registrar) = active_registrar() else {
        return false;
    };
    if registrar.inner.selectables.borrow().is_empty() {
        return false;
    }
    registrar.select_all();
    true
}

/// Window-space bounds of the active [`SelectionContainer`](crate::widgets::SelectionContainer)'s
/// first highlighted line, if any.
pub fn active_selection_bounds() -> Option<Rect> {
    active_registrar()?.first_highlight_in_window()
}

#[cfg(test)]
#[path = "tests/selection_container_tests.rs"]
mod tests;
