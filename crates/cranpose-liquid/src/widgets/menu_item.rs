// The rows of a menu, the scope that declares them, and their order on the card.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use super::{content_scope::ScopeContent, menu_placement::RowDirection};

/// One menu entry.
#[derive(Clone, Debug, PartialEq)]
pub struct LiquidMenuItem {
    /// The text shown on the row.
    pub label: String,
    /// Optional leading icon (24×24 path data).
    pub icon: Option<&'static str>,
    /// Draws the leading checkmark (selected state).
    pub checked: bool,
    /// Destructive styling.
    pub destructive: bool,
    /// Starts a new visual section (full-width hairline above).
    pub section_start: bool,
    /// A non-interactive gray section header ("Show").
    pub header: bool,
    /// Selecting this row keeps the menu open (an accordion row: the caller
    /// swaps `items` and the surface morphs to the new size in place).
    pub keeps_open: bool,
    /// Optional gray second line under the label (the reference sort/filter
    /// rows describe their current state: "Sections. Unread messages on
    /// top."). Accordion rows draw a trailing chevron when present.
    pub subtitle: Option<String>,
    /// Whether the row runs its action. A disabled row is gray, and a press
    /// on it leaves the menu open.
    pub enabled: bool,
}

impl LiquidMenuItem {
    /// Creates a plain row that shows `label`.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            checked: false,
            destructive: false,
            section_start: false,
            header: false,
            keeps_open: false,
            subtitle: None,
            enabled: true,
        }
    }

    /// A gray, non-interactive section header row.
    pub fn header(label: impl Into<String>) -> Self {
        Self {
            header: true,
            ..Self::new(label)
        }
    }

    /// Returns the row with a leading icon, given as path data on a 24 by 24 grid.
    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Returns the row with its leading check mark shown or hidden.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Returns the row styled as a destructive action.
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self
    }

    /// Returns the row marked as the start of a new section, with a full-width hairline above it.
    pub fn section_start(mut self) -> Self {
        self.section_start = true;
        self
    }

    /// Marks an accordion row: selecting it keeps the menu open while the
    /// caller swaps the item list (the surface morphs to the new size).
    pub fn keeps_open(mut self) -> Self {
        self.keeps_open = true;
        self
    }

    /// Returns the row enabled or disabled, as Compose's
    /// `DropdownMenuItem(enabled = …)`.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    // Whether a pointer can choose the row.
    pub(super) fn is_choosable(&self) -> bool {
        self.enabled && !self.header
    }

    /// Gray descriptive second line under the label.
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }
}

#[derive(Clone)]
pub(super) struct LiquidMenuEntry {
    pub(super) item: LiquidMenuItem,
    pub(super) action: Option<Rc<dyn Fn()>>,
}

/// The scope a menu's rows are declared in.
///
/// Each row carries its own action, so a caller never dispatches on a row
/// index and never keeps a parallel list to look one up in. The first action
/// stays closest to the trigger when the menu opens upward.
pub struct LiquidMenuScope {
    entries: ScopeContent<LiquidMenuEntry>,
    section_next: Cell<bool>,
}

impl LiquidMenuScope {
    /// An interactive row. Tapping it runs `on_click`, then dismisses the menu
    /// unless the item [keeps open](LiquidMenuItem::keeps_open()).
    pub fn item(&self, item: LiquidMenuItem, on_click: impl Fn() + 'static) {
        self.push(LiquidMenuEntry {
            item,
            action: Some(Rc::new(on_click)),
        });
    }

    /// A gray, non-interactive section title.
    pub fn header(&self, label: impl Into<String>) {
        self.push(LiquidMenuEntry {
            item: LiquidMenuItem::header(label),
            action: None,
        });
    }

    /// Starts a new section: the next row declared is drawn under a hairline.
    pub fn separator(&self) {
        self.section_next.set(true);
    }

    fn push(&self, mut entry: LiquidMenuEntry) {
        if self.section_next.replace(false) {
            entry.item.section_start = true;
        }
        self.entries.push(entry);
    }
}

pub(super) fn collect_entries(content: impl FnOnce(&LiquidMenuScope)) -> Vec<LiquidMenuEntry> {
    ScopeContent::collect(
        |entries| LiquidMenuScope {
            entries,
            section_next: Cell::new(false),
        },
        content,
    )
}

pub(super) fn menu_items_changed(
    last: &RefCell<Option<Rc<Vec<LiquidMenuEntry>>>>,
    items: &Rc<Vec<LiquidMenuEntry>>,
) -> bool {
    let mut previous = last.borrow_mut();
    let changed = previous.as_ref().is_some_and(|previous| {
        !previous
            .iter()
            .map(|entry| &entry.item)
            .eq(items.iter().map(|entry| &entry.item))
    });
    *previous = Some(Rc::clone(items));
    changed
}

pub(super) fn menu_display_rows(
    items: &[LiquidMenuEntry],
    rows: RowDirection,
) -> impl Iterator<Item = (usize, bool)> + '_ {
    let opens_up = rows == RowDirection::Up;
    let mut cursor = if opens_up { items.len() } else { 0 };
    std::iter::from_fn(move || {
        let (start, end) = if opens_up {
            if cursor == 0 {
                return None;
            }
            let end = cursor;
            let start = items[..end]
                .iter()
                .rposition(|entry| entry.item.header || entry.item.section_start)
                .unwrap_or(0);
            cursor = start;
            (start, end)
        } else {
            if cursor == items.len() {
                return None;
            }
            let start = cursor;
            let end = items[start + 1..]
                .iter()
                .position(|entry| entry.item.header || entry.item.section_start)
                .map_or(items.len(), |offset| start + 1 + offset);
            cursor = end;
            (start, end)
        };
        Some((start, end))
    })
    .enumerate()
    .flat_map(move |(group, (start, end))| {
        let header = items[start].item.header.then_some(start);
        let body_start = start + usize::from(header.is_some());
        let first = header.unwrap_or(if opens_up { end - 1 } else { start });
        header
            .into_iter()
            .chain((body_start..end).map(move |index| {
                if opens_up {
                    end - 1 - (index - body_start)
                } else {
                    index
                }
            }))
            .map(move |index| (index, group > 0 && index == first))
    })
}
