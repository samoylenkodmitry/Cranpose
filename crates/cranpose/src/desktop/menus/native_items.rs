use muda::{CheckMenuItem, IsMenuItem, MenuId, PredefinedMenuItem, Submenu};

use super::accelerator::accelerator;
use crate::menu_host::{Menu, MenuEntry};

pub(super) fn build_items(entries: &[MenuEntry], path: &str) -> Vec<Box<dyn IsMenuItem>> {
    let mut items: Vec<Box<dyn IsMenuItem>> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let id = MenuId::new(format!("{path}/{index}"));
        match entry {
            MenuEntry::Item(item) => {
                items.push(Box::new(muda::MenuItem::with_id(
                    id,
                    &item.label,
                    item.enabled,
                    item.shortcut.and_then(accelerator),
                )));
            }
            MenuEntry::Check(item) => {
                items.push(Box::new(CheckMenuItem::with_id(
                    id,
                    &item.label,
                    item.enabled,
                    item.checked,
                    None,
                )));
            }
            MenuEntry::Separator => items.push(Box::new(PredefinedMenuItem::separator())),
            MenuEntry::Submenu(menu) => {
                if let Some(submenu) = build_submenu(menu, &format!("{path}/{index}")) {
                    items.push(Box::new(submenu));
                }
            }
        }
    }
    items
}

pub(super) fn build_submenu(menu: &Menu, path: &str) -> Option<Submenu> {
    let items = build_items(&menu.entries, path);
    match Submenu::with_id_and_items(MenuId::new(path), &menu.title, true, &item_refs(&items)) {
        Ok(submenu) => Some(submenu),
        Err(error) => {
            log::warn!(
                "cranpose: the menu {:?} could not be built: {error}",
                menu.title
            );
            None
        }
    }
}

pub(super) fn item_refs(items: &[Box<dyn IsMenuItem>]) -> Vec<&dyn IsMenuItem> {
    items.iter().map(Box::as_ref).collect()
}
