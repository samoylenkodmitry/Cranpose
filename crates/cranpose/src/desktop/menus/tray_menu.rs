use crate::{
    dbus::{Dict, Variant},
    menu_host::MenuEntry,
};

// The menu of the tray icon as `com.canonical.dbusmenu` numbers it: the menu
// itself is 0. A menu of another shape gets new numbers, so a click on an item
// that the panel still shows runs no other one.
pub(super) struct TrayMenu {
    revision: u32,
    first: i32,
    // The menu itself, then each line before the lines of its submenu.
    lines: Vec<Line>,
}

#[derive(PartialEq)]
struct Line {
    path: String,
    kind: LineKind,
    label: String,
    enabled: bool,
}

#[derive(PartialEq)]
enum LineKind {
    Item,
    Check { checked: bool },
    Separator,
    Submenu { lines: Vec<usize> },
}

pub(super) type Properties = Dict<&'static str, Variant>;
pub(super) type Layout = (i32, Properties, Vec<Variant>);

pub(super) enum MenuChange {
    Lines(Vec<(i32, Properties)>),
    Layout { revision: u32 },
}

impl TrayMenu {
    pub(super) fn new(entries: &[MenuEntry]) -> Self {
        Self {
            revision: 1,
            first: 0,
            lines: numbered(entries),
        }
    }

    // The menu with `entries` in place of its own, unless they show the same.
    pub(super) fn replaced(&self, entries: &[MenuEntry]) -> Option<(Self, MenuChange)> {
        let lines = numbered(entries);
        if lines == self.lines {
            return None;
        }
        let same_shape = lines.len() == self.lines.len()
            && lines
                .iter()
                .zip(&self.lines)
                .all(|(new, old)| new.kind.has_shape_of(&old.kind));
        if same_shape {
            let menu = Self { lines, ..*self };
            let changed = (0..menu.lines.len())
                .filter(|&index| menu.lines[index] != self.lines[index])
                .map(|index| (menu.id(index), menu.properties(index, &[])))
                .collect();
            return Some((menu, MenuChange::Lines(changed)));
        }
        let used = i32::try_from(self.lines.len()).unwrap_or(i32::MAX);
        let menu = Self {
            revision: self.revision.wrapping_add(1),
            first: self.first.checked_add(used).unwrap_or(0),
            lines,
        };
        let revision = menu.revision;
        Some((menu, MenuChange::Layout { revision }))
    }

    pub(super) const fn revision(&self) -> u32 {
        self.revision
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = i32> {
        (0..self.lines.len()).map(|index| self.id(index))
    }

    // The line `id` with the lines below it, `depth` levels deep. A negative
    // depth has no end.
    pub(super) fn layout(&self, id: i32, depth: i32, names: &[&str]) -> Option<Layout> {
        self.index(id)
            .map(|index| self.layout_at(index, depth, names))
    }

    pub(super) fn properties_of(&self, id: i32, names: &[&str]) -> Option<Properties> {
        self.index(id).map(|index| self.properties(index, names))
    }

    // Where the app finds the item `id`, when a click may run it.
    pub(super) fn clicked(&self, id: i32) -> Option<&str> {
        let line = &self.lines[self.index(id)?];
        let runs = matches!(line.kind, LineKind::Item | LineKind::Check { .. });
        (runs && line.enabled).then_some(line.path.as_str())
    }

    pub(super) fn holds(&self, id: i32) -> bool {
        self.index(id).is_some()
    }

    fn id(&self, index: usize) -> i32 {
        match i32::try_from(index) {
            Ok(0) => 0,
            Ok(index) => self.first.saturating_add(index),
            Err(_) => i32::MAX,
        }
    }

    fn index(&self, id: i32) -> Option<usize> {
        if id == 0 {
            return Some(0);
        }
        usize::try_from(id.checked_sub(self.first)?)
            .ok()
            .filter(|index| (1..self.lines.len()).contains(index))
    }

    fn layout_at(&self, index: usize, depth: i32, names: &[&str]) -> Layout {
        let below = match &self.lines[index].kind {
            LineKind::Submenu { lines } if depth != 0 => lines
                .iter()
                .map(|&line| Variant::new(self.layout_at(line, depth.saturating_sub(1), names)))
                .collect(),
            _ => Vec::new(),
        };
        (self.id(index), self.properties(index, names), below)
    }

    fn properties(&self, index: usize, names: &[&str]) -> Properties {
        let line = &self.lines[index];
        let mut properties = match line.kind {
            LineKind::Separator => vec![("type", Variant::new("separator"))],
            _ => vec![
                ("label", Variant::new(line.label.clone())),
                ("enabled", Variant::new(line.enabled)),
            ],
        };
        match line.kind {
            LineKind::Check { checked } => properties.extend([
                ("toggle-type", Variant::new("checkmark")),
                ("toggle-state", Variant::new(i32::from(checked))),
            ]),
            LineKind::Submenu { .. } => {
                properties.push(("children-display", Variant::new("submenu")));
            }
            LineKind::Item | LineKind::Separator => {}
        }
        // No names ask for every property.
        properties.retain(|(name, _)| names.is_empty() || names.contains(name));
        Dict(properties)
    }
}

impl LineKind {
    fn has_shape_of(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Submenu { lines }, Self::Submenu { lines: others }) => lines == others,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

fn numbered(entries: &[MenuEntry]) -> Vec<Line> {
    let mut lines = Vec::with_capacity(entries.len() + 1);
    push_submenu(&mut lines, "tray".to_owned(), "", entries);
    lines
}

fn push_submenu(lines: &mut Vec<Line>, path: String, title: &str, entries: &[MenuEntry]) {
    let at = lines.len();
    lines.push(Line {
        path,
        kind: LineKind::Separator,
        label: access_key(title),
        enabled: true,
    });
    let mut below = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        below.push(lines.len());
        let path = format!("{}/{index}", lines[at].path);
        let (kind, label, enabled) = match entry {
            MenuEntry::Submenu(menu) => {
                push_submenu(lines, path, &menu.title, &menu.entries);
                continue;
            }
            MenuEntry::Item(item) => (LineKind::Item, access_key(&item.label), item.enabled),
            MenuEntry::Check(item) => {
                let checked = item.checked;
                let kind = LineKind::Check { checked };
                (kind, access_key(&item.label), item.enabled)
            }
            MenuEntry::Separator => (LineKind::Separator, String::new(), true),
        };
        lines.push(Line {
            path,
            kind,
            label,
            enabled,
        });
    }
    lines[at].kind = LineKind::Submenu { lines: below };
}

// The letter after `&` picks the item on the keyboard, as in the menus of the
// other systems. The panel reads `_` for it.
fn access_key(label: &str) -> String {
    let mut marked = String::with_capacity(label.len());
    let mut letters = label.chars().peekable();
    while let Some(letter) = letters.next() {
        match letter {
            '_' => marked.push_str("__"),
            '&' if letters.next_if_eq(&'&').is_some() => marked.push('&'),
            '&' => marked.push('_'),
            letter => marked.push(letter),
        }
    }
    marked
}
