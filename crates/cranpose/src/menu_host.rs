//! Host-side bridge for declarative [`Tray`], [`MenuBar`], and [`GlobalShortcut`]
//! declarations.
//!
//! External platform shells and operating-system compositors (such as CranOS)
//! inspect registered tray icons, window menu bars, and global keyboard
//! shortcuts on the UI thread without pulling desktop windowing crates.

use std::rc::Rc;

use cranpose_core::{DisposableEffect, SideEffect, remember};
use cranpose_ui::{ImageBitmap, Key, Modifiers, composable};

use crate::WindowState;

/// The keys that run a menu item without opening its menu: Compose
/// Desktop's `KeyShortcut`. Its modifiers read as in key events: `ctrl` is the
/// Control key, and [`Modifiers::COMMAND`] names Command on macOS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyShortcut {
    /// The key pressed with the modifiers.
    pub key: Key,
    /// The modifiers held with the key.
    pub modifiers: Modifiers,
}

impl KeyShortcut {
    /// `key` with `modifiers` held.
    pub fn new(key: Key, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }
}

/// A menu item that runs `on_click` when chosen: Compose Desktop's `Item`.
#[derive(Clone)]
pub struct MenuItem {
    /// The text the menu shows.
    pub label: String,
    /// Whether the item can be chosen; a disabled item shows dimmed.
    pub enabled: bool,
    /// The keys that choose the item without opening its menu.
    pub shortcut: Option<KeyShortcut>,
    /// Runs when the item is chosen, as an event handler runs.
    pub on_click: Rc<dyn Fn()>,
}

impl MenuItem {
    /// An enabled item `label` without a shortcut.
    pub fn new(label: impl Into<String>, on_click: impl Fn() + 'static) -> Self {
        Self {
            label: label.into(),
            enabled: true,
            shortcut: None,
            on_click: Rc::new(on_click),
        }
    }

    /// The item with `enabled` set.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The item with `shortcut`.
    pub fn shortcut(mut self, shortcut: KeyShortcut) -> Self {
        self.shortcut = Some(shortcut);
        self
    }
}

/// A menu item with a check mark: Compose Desktop's `CheckboxItem`.
#[derive(Clone)]
pub struct CheckItem {
    /// The text the menu shows.
    pub label: String,
    /// Whether the check mark shows.
    pub checked: bool,
    /// Whether the item can be chosen.
    pub enabled: bool,
    /// Runs with the state a click asks for. The mark shows `checked` again
    /// at the next composition, so it stays where the app keeps it.
    pub on_change: Rc<dyn Fn(bool)>,
}

impl CheckItem {
    /// An enabled item `label`, checked when `checked` is set.
    pub fn new(
        label: impl Into<String>,
        checked: bool,
        on_change: impl Fn(bool) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            checked,
            enabled: true,
            on_change: Rc::new(on_change),
        }
    }

    /// The item with `enabled` set.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// One line of a menu.
#[derive(Clone)]
pub enum MenuEntry {
    /// An item that runs a callback.
    Item(MenuItem),
    /// An item with a check mark.
    Check(CheckItem),
    /// A line between groups of items.
    Separator,
    /// An item that opens a menu of its own.
    Submenu(Menu),
}

/// A titled list of entries: a menu of the menu bar or a submenu. Compose
/// Desktop's `Menu`.
#[derive(Clone)]
pub struct Menu {
    /// The title the menu bar or the parent menu shows.
    pub title: String,
    /// The entries, top to bottom.
    pub entries: Vec<MenuEntry>,
}

impl Menu {
    /// An empty menu `title`.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            entries: Vec::new(),
        }
    }

    /// The menu with `item` added at the end.
    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(MenuEntry::Item(item));
        self
    }

    /// The menu with `item` added at the end.
    pub fn check(mut self, item: CheckItem) -> Self {
        self.entries.push(MenuEntry::Check(item));
        self
    }

    /// The menu with a separator added at the end.
    pub fn separator(mut self) -> Self {
        self.entries.push(MenuEntry::Separator);
        self
    }

    /// The menu with `menu` added at the end as a submenu.
    pub fn submenu(mut self, menu: Self) -> Self {
        self.entries.push(MenuEntry::Submenu(menu));
        self
    }
}

/// What a tray icon shows and does: Compose Desktop's `Tray` arguments.
#[derive(Clone)]
pub struct TraySpec {
    /// The icon, in its pixel size; 32 by 32 or 64 by 64 suits most trays.
    pub icon: ImageBitmap,
    /// The text that shows while the pointer rests on the icon.
    pub tooltip: String,
    /// The menu a click on the icon opens: a right click when `on_action` is
    /// set, else any click.
    pub menu: Vec<MenuEntry>,
    /// Runs on a left click of the icon. Linux trays may not report clicks.
    pub on_action: Option<Rc<dyn Fn()>>,
    /// Whether macOS draws the icon as a template: only the icon's opacity
    /// counts, and the menu bar colors it to match its light or dark look.
    /// The other systems draw the icon as it is.
    pub template: bool,
}

impl TraySpec {
    /// A tray icon with `tooltip` and no menu.
    pub fn new(icon: ImageBitmap, tooltip: impl Into<String>) -> Self {
        Self {
            icon,
            tooltip: tooltip.into(),
            menu: Vec::new(),
            on_action: None,
            template: false,
        }
    }

    /// The tray with its icon drawn as a template on macOS. See
    /// [`template`](Self::template).
    pub fn templated(mut self) -> Self {
        self.template = true;
        self
    }

    /// The tray with `menu` as its menu.
    pub fn menu(mut self, menu: Vec<MenuEntry>) -> Self {
        self.menu = menu;
        self
    }

    /// The tray with `on_action` run on a left click.
    pub fn on_action(mut self, on_action: impl Fn() + 'static) -> Self {
        self.on_action = Some(Rc::new(on_action));
        self
    }
}

/// Shows a tray icon while this composable is in the composition. On single-app
/// desktop shells the last `Tray` composed wins; multi-app OS hosts may display
/// every active tray simultaneously.
#[composable(no_skip)]
pub fn Tray(spec: TraySpec) {
    let owner = remember(next_owner).with(|owner| *owner);
    SideEffect(move || with_requests(|requests| requests.set_tray(owner, spec)));
    DisposableEffect(owner, move |scope| {
        scope.on_dispose(move || with_requests(|requests| requests.clear_tray(owner)))
    });
}

/// Shows `menus` in the menu bar while this composable is in the
/// composition: on macOS after the application menu, which keeps About,
/// Hide and Quit, on Windows in the main window, on Linux in a bar
/// Cranpose draws at the top of the main window, and on external OS shells
/// (such as CranOS) in the system menu bar for the enclosing window.
#[composable(no_skip)]
pub fn MenuBar(menus: Vec<Menu>) {
    let owner = remember(next_owner).with(|owner| *owner);
    let window = crate::LocalWindowState::current();
    SideEffect(move || with_requests(|requests| requests.set_menu_bar(owner, window, menus)));
    DisposableEffect(owner, move |scope| {
        scope.on_dispose(move || with_requests(|requests| requests.clear_menu_bar(owner)))
    });
}

/// Runs `on_press` each time the person presses `shortcut`, whichever
/// application has the keyboard focus, while this composable is in the
/// composition. The modifiers read as in [`KeyShortcut`]. While two
/// `GlobalShortcut`s ask for the same keys, the last one composed runs.
///
/// macOS, Windows, X11, and external OS shells (such as CranOS) deliver the
/// keys. A Wayland compositor gives keys only to the focused application, so
/// in a Wayland session the keys arrive while an X11 window or a window of
/// the app has the focus.
#[cfg(feature = "host-global-shortcuts")]
#[composable(no_skip)]
pub fn GlobalShortcut(shortcut: KeyShortcut, on_press: impl Fn() + 'static) {
    let owner = remember(next_owner).with(|owner| *owner);
    let on_press: Rc<dyn Fn()> = Rc::new(on_press);
    SideEffect(move || with_requests(|requests| requests.set_shortcut(owner, shortcut, on_press)));
    DisposableEffect(owner, move |scope| {
        scope.on_dispose(move || with_requests(|requests| requests.clear_shortcut(owner)))
    });
}

/// Snapshot of a tray icon registered by [`Tray`].
#[derive(Clone)]
pub struct HostTray {
    /// Stable composition owner identifier for invoking actions on this tray.
    pub owner: u64,
    /// Declared tray icon, tooltip, and menu specification.
    pub spec: TraySpec,
}

/// Snapshot of a menu bar registered by [`MenuBar`].
#[derive(Clone)]
pub struct HostMenuBar {
    /// Stable composition owner identifier for invoking items on this menu bar.
    pub owner: u64,
    /// Enclosing window state when composed inside a declarative window.
    pub window: Option<WindowState>,
    /// Top-level menus declared for this owner.
    pub menus: Vec<Menu>,
}

/// Snapshot of a global shortcut registered by [`GlobalShortcut`].
#[cfg(feature = "host-global-shortcuts")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostShortcut {
    /// Stable composition owner identifier.
    pub owner: u64,
    /// Trigger key and modifier combination.
    pub shortcut: KeyShortcut,
}

/// Returns a monotonic revision bumped whenever any tray, menu bar, or global
/// shortcut changes on the current UI thread.
pub fn revision() -> u64 {
    with_requests(|requests| requests.revision)
}

/// Returns every currently mounted [`Tray`] declaration in composition order.
pub fn trays() -> Vec<HostTray> {
    with_requests(|requests| {
        requests
            .trays
            .iter()
            .map(|(owner, spec)| HostTray {
                owner: *owner,
                spec: spec.clone(),
            })
            .collect()
    })
}

/// Returns every currently mounted [`MenuBar`] declaration in composition order.
pub fn menu_bars() -> Vec<HostMenuBar> {
    with_requests(|requests| {
        requests
            .menu_bars
            .iter()
            .map(|(owner, window, menus)| HostMenuBar {
                owner: *owner,
                window: *window,
                menus: menus.clone(),
            })
            .collect()
    })
}

/// Returns every currently mounted [`GlobalShortcut`] declaration in composition order.
#[cfg(feature = "host-global-shortcuts")]
pub fn shortcuts() -> Vec<HostShortcut> {
    with_requests(|requests| {
        requests
            .shortcuts
            .iter()
            .map(|req| HostShortcut {
                owner: req.owner,
                shortcut: req.shortcut,
            })
            .collect()
    })
}

/// Invokes the last-composed [`GlobalShortcut`] matching `shortcut` on the current UI thread.
///
/// Returns `true` when a registered shortcut matched and ran.
#[cfg(feature = "host-global-shortcuts")]
pub fn dispatch_shortcut(shortcut: KeyShortcut) -> bool {
    let callback = with_requests(|requests| {
        requests
            .shortcuts
            .iter()
            .rev()
            .find(|req| req.shortcut == shortcut)
            .map(|req| Rc::clone(&req.on_press))
    });
    let Some(callback) = callback else {
        return false;
    };
    callback();
    true
}

/// Invokes the primary left-click action of the tray owned by `owner`.
///
/// Returns `true` when the tray exists and declared `on_action`.
pub fn invoke_tray_action(owner: u64) -> bool {
    let callback = with_requests(|requests| {
        requests
            .trays
            .iter()
            .find(|(held, _)| *held == owner)
            .and_then(|(_, spec)| spec.on_action.clone())
    });
    let Some(callback) = callback else {
        return false;
    };
    callback();
    true
}

/// Invokes the menu item or check item at `path` within the tray owned by `owner`.
///
/// Returns `true` when an enabled actionable entry existed at `path` and ran.
pub fn invoke_tray_entry(owner: u64, path: &[usize]) -> bool {
    let callback = with_requests(|requests| {
        let (_, spec) = requests.trays.iter().find(|(held, _)| *held == owner)?;
        entry_callback(&spec.menu, path)
    });
    let Some(callback) = callback else {
        return false;
    };
    callback();
    true
}

/// Invokes the menu item or check item at `(menu_index, path)` within the menu bar owned by `owner`.
///
/// Returns `true` when an enabled actionable entry existed and ran.
pub fn invoke_menu_bar_entry(owner: u64, menu_index: usize, path: &[usize]) -> bool {
    let callback = with_requests(|requests| {
        let (_, _, menus) = requests
            .menu_bars
            .iter()
            .find(|(held, _, _)| *held == owner)?;
        let menu = menus.get(menu_index)?;
        entry_callback(&menu.entries, path)
    });
    let Some(callback) = callback else {
        return false;
    };
    callback();
    true
}

fn entry_callback(mut entries: &[MenuEntry], path: &[usize]) -> Option<Rc<dyn Fn()>> {
    let (&last, parents) = path.split_last()?;
    for &idx in parents {
        let MenuEntry::Submenu(sub) = entries.get(idx)? else {
            return None;
        };
        entries = &sub.entries;
    }
    match entries.get(last)? {
        MenuEntry::Item(item) if item.enabled => Some(Rc::clone(&item.on_click)),
        MenuEntry::Check(item) if item.enabled => {
            let on_change = Rc::clone(&item.on_change);
            let next = !item.checked;
            Some(Rc::new(move || on_change(next)))
        }
        _ => None,
    }
}

pub(crate) fn next_owner() -> u64 {
    crate::thread_state::with(|state| {
        let owner = state.native_menus_next_owner.get() + 1;
        state.native_menus_next_owner.set(owner);
        owner
    })
}

pub(crate) fn with_requests<R>(f: impl FnOnce(&mut MenuRegistry) -> R) -> R {
    crate::thread_state::with(|state| f(&mut state.native_menus.borrow_mut()))
}

#[cfg(feature = "host-global-shortcuts")]
pub(crate) struct ShortcutEntry {
    pub(crate) owner: u64,
    pub(crate) shortcut: KeyShortcut,
    pub(crate) on_press: Rc<dyn Fn()>,
}

#[derive(Default)]
pub(crate) struct MenuRegistry {
    pub(crate) trays: Vec<(u64, TraySpec)>,
    pub(crate) menu_bars: Vec<(u64, Option<WindowState>, Vec<Menu>)>,
    pub(crate) revision: u64,
    #[cfg(feature = "host-global-shortcuts")]
    pub(crate) shortcuts: Vec<ShortcutEntry>,
    #[cfg(feature = "host-global-shortcuts")]
    pub(crate) shortcuts_revision: u64,
    #[cfg(all(
        feature = "desktop-menus",
        feature = "renderer-wgpu",
        any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_arch = "wasm32"))
        )
    ))]
    pub(crate) drawn_bar: Option<cranpose_core::MutableState<u64>>,
}

impl MenuRegistry {
    #[cfg(all(
        feature = "desktop-menus",
        feature = "renderer-wgpu",
        any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_arch = "wasm32"))
        )
    ))]
    pub(crate) fn active_tray(&self) -> Option<&TraySpec> {
        self.trays.last().map(|(_, spec)| spec)
    }

    #[cfg(all(
        feature = "desktop-menus",
        feature = "renderer-wgpu",
        any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_arch = "wasm32"))
        )
    ))]
    pub(crate) fn active_menu_bar(&self) -> Option<&[Menu]> {
        self.menu_bars.last().map(|(_, _, menus)| menus.as_slice())
    }

    fn set_tray(&mut self, owner: u64, spec: TraySpec) {
        if let Some((_, current)) = self.trays.iter_mut().find(|(held, _)| *held == owner) {
            let same = same_tray(current, &spec);
            *current = spec;
            if !same {
                self.revision += 1;
            }
        } else {
            self.trays.push((owner, spec));
            self.revision += 1;
        }
    }

    fn clear_tray(&mut self, owner: u64) {
        let before = self.trays.len();
        self.trays.retain(|(held, _)| *held != owner);
        if self.trays.len() != before {
            self.revision += 1;
        }
    }

    fn set_menu_bar(&mut self, owner: u64, window: Option<WindowState>, menus: Vec<Menu>) {
        if let Some((_, cur_win, current)) = self
            .menu_bars
            .iter_mut()
            .find(|(held, _, _)| *held == owner)
        {
            let same = *cur_win == window
                && current.len() == menus.len()
                && current.iter().zip(&menus).all(|(a, b)| same_menu(a, b));
            *cur_win = window;
            *current = menus;
            if !same {
                self.revision += 1;
            }
        } else {
            self.menu_bars.push((owner, window, menus));
            self.revision += 1;
        }
        self.redraw_bar();
    }

    fn clear_menu_bar(&mut self, owner: u64) {
        let before = self.menu_bars.len();
        self.menu_bars.retain(|(held, _, _)| *held != owner);
        if self.menu_bars.len() != before {
            self.revision += 1;
            self.redraw_bar();
        }
    }

    #[cfg(feature = "host-global-shortcuts")]
    fn set_shortcut(&mut self, owner: u64, shortcut: KeyShortcut, on_press: Rc<dyn Fn()>) {
        match self.shortcuts.iter_mut().find(|req| req.owner == owner) {
            Some(req) => {
                if req.shortcut != shortcut {
                    req.shortcut = shortcut;
                    self.shortcuts_revision += 1;
                    self.revision += 1;
                }
                req.on_press = on_press;
            }
            None => {
                self.shortcuts.push(ShortcutEntry {
                    owner,
                    shortcut,
                    on_press,
                });
                self.shortcuts_revision += 1;
                self.revision += 1;
            }
        }
    }

    #[cfg(feature = "host-global-shortcuts")]
    fn clear_shortcut(&mut self, owner: u64) {
        let before = self.shortcuts.len();
        self.shortcuts.retain(|req| req.owner != owner);
        if self.shortcuts.len() != before {
            self.shortcuts_revision += 1;
            self.revision += 1;
        }
    }

    fn redraw_bar(&self) {
        #[cfg(all(
            feature = "desktop-menus",
            feature = "renderer-wgpu",
            any(
                target_os = "macos",
                target_os = "windows",
                all(target_os = "linux", not(target_arch = "wasm32"))
            )
        ))]
        if let Some(drawn) = self.drawn_bar {
            drawn.update(|count| *count += 1);
        }
    }

    #[cfg(all(
        feature = "desktop-menus",
        feature = "renderer-wgpu",
        any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_arch = "wasm32"))
        )
    ))]
    pub(crate) fn entry(&self, path: &str) -> Option<&MenuEntry> {
        let mut parts = path.split('/');
        let mut entries: &[MenuEntry] = match parts.next()? {
            "tray" => &self.active_tray()?.menu,
            "bar" => {
                &self
                    .active_menu_bar()?
                    .get(parts.next()?.parse::<usize>().ok()?)?
                    .entries
            }
            _ => return None,
        };
        let mut entry = None;
        for part in parts {
            let found = entries.get(part.parse::<usize>().ok()?)?;
            if let MenuEntry::Submenu(menu) = found {
                entries = &menu.entries;
            }
            entry = Some(found);
        }
        entry
    }

    #[cfg(all(
        feature = "robot",
        feature = "desktop-menus",
        feature = "renderer-wgpu",
        any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_arch = "wasm32"))
        )
    ))]
    pub(crate) fn id_of(&self, surface: MenuSurface, labels: &[String]) -> Option<String> {
        use std::fmt::Write;

        let (mut path, mut entries, rest) = match surface {
            MenuSurface::Tray => ("tray".to_owned(), &self.active_tray()?.menu[..], labels),
            MenuSurface::Bar => {
                let (title, rest) = labels.split_first()?;
                let menus = self.active_menu_bar()?;
                let index = menus.iter().position(|menu| &menu.title == title)?;
                (format!("bar/{index}"), &menus[index].entries[..], rest)
            }
        };
        for label in rest {
            let index = entries.iter().position(|entry| {
                let text = match entry {
                    MenuEntry::Item(item) => Some(item.label.as_str()),
                    MenuEntry::Check(item) => Some(item.label.as_str()),
                    MenuEntry::Submenu(menu) => Some(menu.title.as_str()),
                    MenuEntry::Separator => None,
                };
                text == Some(label.as_str())
            })?;
            let _ = write!(path, "/{index}");
            if let MenuEntry::Submenu(menu) = &entries[index] {
                entries = &menu.entries;
            }
        }
        Some(path)
    }
}

#[cfg(all(
    feature = "robot",
    feature = "desktop-menus",
    feature = "renderer-wgpu",
    any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_arch = "wasm32"))
    )
))]
pub(crate) enum MenuSurface {
    Tray,
    Bar,
}

fn same_tray(a: &TraySpec, b: &TraySpec) -> bool {
    a.icon == b.icon
        && a.tooltip == b.tooltip
        && a.on_action.is_some() == b.on_action.is_some()
        && same_entries(&a.menu, &b.menu)
}

fn same_menu(a: &Menu, b: &Menu) -> bool {
    a.title == b.title && same_entries(&a.entries, &b.entries)
}

fn same_entries(a: &[MenuEntry], b: &[MenuEntry]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|pair| match pair {
            (MenuEntry::Item(a), MenuEntry::Item(b)) => {
                a.label == b.label && a.enabled == b.enabled && a.shortcut == b.shortcut
            }
            (MenuEntry::Check(a), MenuEntry::Check(b)) => {
                a.label == b.label && a.enabled == b.enabled && a.checked == b.checked
            }
            (MenuEntry::Separator, MenuEntry::Separator) => true,
            (MenuEntry::Submenu(a), MenuEntry::Submenu(b)) => same_menu(a, b),
            _ => false,
        })
}
