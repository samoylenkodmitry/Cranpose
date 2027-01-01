//! A tray icon and a native menu bar for desktop apps: Compose Desktop's
//! `Tray` and `MenuBar`. A composition describes them with [`Tray`] and
//! [`MenuBar`]; the desktop shell builds them on its main thread before the
//! event loop waits, and runs an item's callback as it runs an event handler.
//!
//! The tray icon shows on macOS, Windows and Linux; on Linux it is a
//! StatusNotifierItem over D-Bus, which GNOME shows with the AppIndicator
//! extension. The menu bar is the macOS application menu bar, after the
//! application menu, and on Windows the window's own menu bar. On Linux,
//! where the system has no menu bar outside GTK windows, Cranpose draws it
//! at the top of the window, as Compose Desktop does: see
//! [`WindowMenuBar`].

use std::{
    rc::Rc,
    sync::{Mutex, PoisonError},
};

#[cfg(any(feature = "global-shortcuts", not(target_os = "linux")))]
mod accelerator;
#[cfg(feature = "global-shortcuts")]
mod global_shortcut;
#[cfg(not(target_os = "linux"))]
mod native_items;
#[cfg_attr(target_os = "linux", path = "menus/status_notifier.rs")]
#[cfg_attr(not(target_os = "linux"), path = "menus/native_tray.rs")]
mod tray;
mod window_menu_bar;

use cranpose_app_shell::AppShell;
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
use cranpose_core::SideEffect;
use cranpose_render_wgpu::WgpuRenderer;
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
use cranpose_ui::composable;
#[cfg(all(feature = "global-shortcuts", feature = "robot"))]
#[doc(hidden)]
pub use global_shortcut::robot_press_global_shortcut;
#[cfg(feature = "global-shortcuts")]
pub(in crate::desktop) use global_shortcut::run_global_shortcut_of_window_key;
#[cfg(target_os = "macos")]
use muda::{PredefinedMenuItem, Submenu};
pub use window_menu_bar::WindowMenuBar;
use winit::event_loop::EventLoopProxy;
#[cfg(not(target_os = "linux"))]
use {
    muda::IsMenuItem,
    native_items::{build_submenu, item_refs},
};

use crate::menu_host::{KeyShortcut, Menu, MenuEntry, TraySpec, with_requests};

// A native menu or tray event, queued by the platform's handler until the
// shell's main thread takes it.
enum NativeEvent {
    // Where the registry finds the item.
    Menu(String),
    TrayAction,
    #[cfg(feature = "global-shortcuts")]
    Shortcut(u32),
}

static EVENTS: Mutex<Vec<NativeEvent>> = Mutex::new(Vec::new());
static WAKER: Mutex<Option<EventLoopProxy>> = Mutex::new(None);
#[cfg(any(feature = "global-shortcuts", not(target_os = "linux")))]
static HANDLERS: std::sync::Once = std::sync::Once::new();

fn queue(event: NativeEvent) {
    EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(event);
    if let Some(waker) = &*WAKER.lock().unwrap_or_else(PoisonError::into_inner) {
        waker.wake_up();
    }
}

// The tray icon and menu bar the shell built, and the actions their items run.
#[derive(Default)]
pub(crate) struct NativeMenus {
    built_revision: u64,
    // A click flipped a check mark natively: build again to show the state
    // the app keeps.
    stale: bool,
    tray: Option<tray::TrayIcon>,
    #[cfg(feature = "global-shortcuts")]
    shortcuts: global_shortcut::DesktopShortcuts,
    #[cfg(target_os = "macos")]
    menu_bar: Option<muda::Menu>,
    #[cfg(target_os = "windows")]
    menu_bar: Option<(muda::Menu, isize)>,
}

impl NativeMenus {
    pub(crate) fn serve(
        &mut self,
        app: &mut AppShell<WgpuRenderer>,
        proxy: &EventLoopProxy,
        menu_bar_due: bool,
        window: Option<&dyn winit::window::Window>,
    ) -> bool {
        *WAKER.lock().unwrap_or_else(PoisonError::into_inner) = Some(proxy.clone());
        #[cfg(any(feature = "global-shortcuts", not(target_os = "linux")))]
        HANDLERS.call_once(|| {
            #[cfg(not(target_os = "linux"))]
            tray::queue_events();
            #[cfg(feature = "global-shortcuts")]
            global_hotkey::GlobalHotKeyEvent::set_event_handler(Some(
                |event: global_hotkey::GlobalHotKeyEvent| {
                    if event.state() == global_hotkey::HotKeyState::Pressed {
                        queue(NativeEvent::Shortcut(event.id()));
                    }
                },
            ));
        });
        #[cfg(feature = "global-shortcuts")]
        with_requests(|requests| self.shortcuts.register(requests));
        let mut reinstall_application_menu = false;
        let revision = with_requests(|requests| requests.revision);
        if (revision != self.built_revision || self.stale) && menu_bar_due {
            reinstall_application_menu = self.build(window);
            self.built_revision = revision;
            self.stale = false;
        }
        let events = std::mem::take(&mut *EVENTS.lock().unwrap_or_else(PoisonError::into_inner));
        for event in events {
            self.run(event, app, proxy);
        }
        reinstall_application_menu
    }

    fn run(
        &mut self,
        event: NativeEvent,
        app: &mut AppShell<WgpuRenderer>,
        proxy: &EventLoopProxy,
    ) {
        let callback: Option<Rc<dyn Fn()>> = with_requests(|requests| match &event {
            NativeEvent::TrayAction => requests.active_tray()?.on_action.clone(),
            #[cfg(feature = "global-shortcuts")]
            NativeEvent::Shortcut(id) => global_shortcut::callback(requests, *id),
            NativeEvent::Menu(id) => match requests.entry(id)? {
                MenuEntry::Item(item) => Some(Rc::clone(&item.on_click)),
                MenuEntry::Check(item) => {
                    // The native mark flipped with the click.
                    self.stale = true;
                    let on_change = Rc::clone(&item.on_change);
                    let asked = !item.checked;
                    let callback: Rc<dyn Fn()> = Rc::new(move || on_change(asked));
                    Some(callback)
                }
                MenuEntry::Separator | MenuEntry::Submenu(_) => None,
            },
        });
        let Some(callback) = callback else {
            return;
        };
        if let Err(error) = super::integration::run_as_event_handler(app, proxy, || callback()) {
            log::warn!("cranpose: a menu action did not apply: {error}");
        }
    }

    fn build(&mut self, window: Option<&dyn winit::window::Window>) -> bool {
        let (tray, menu_bar) = with_requests(|requests| {
            (
                requests.active_tray().cloned(),
                requests.active_menu_bar().map(<[Menu]>::to_vec),
            )
        });
        self.build_tray(tray.as_ref());
        self.build_menu_bar(menu_bar, window)
    }

    fn build_tray(&mut self, spec: Option<&TraySpec>) {
        match (&mut self.tray, spec) {
            (tray, None) => *tray = None,
            (Some(tray), Some(spec)) => tray.show(spec),
            (tray, Some(spec)) => *tray = tray::TrayIcon::new(spec),
        }
    }

    #[cfg(target_os = "macos")]
    fn build_menu_bar(
        &mut self,
        menus: Option<Vec<Menu>>,
        _window: Option<&dyn winit::window::Window>,
    ) -> bool {
        let Some(menus) = menus else {
            if let Some(menu_bar) = self.menu_bar.take() {
                menu_bar.remove_for_nsapp();
                return true;
            }
            return false;
        };
        let menu_bar = muda::Menu::new();
        let application = Submenu::with_items(
            "",
            true,
            &[
                &PredefinedMenuItem::about(None, None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::services(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::hide(None),
                &PredefinedMenuItem::hide_others(None),
                &PredefinedMenuItem::show_all(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::quit(None),
            ],
        );
        let mut items: Vec<Box<dyn IsMenuItem>> = Vec::with_capacity(menus.len() + 1);
        match application {
            Ok(application) => items.push(Box::new(application)),
            Err(error) => log::warn!("cranpose: the application menu could not be built: {error}"),
        }
        for (index, menu) in menus.iter().enumerate() {
            if let Some(submenu) = build_submenu(menu, &format!("bar/{index}")) {
                items.push(Box::new(submenu));
            }
        }
        if let Err(error) = menu_bar.append_items(&item_refs(&items)) {
            log::warn!("cranpose: the menu bar could not be built: {error}");
        }
        menu_bar.init_for_nsapp();
        self.menu_bar = Some(menu_bar);
        false
    }

    #[cfg(target_os = "windows")]
    fn build_menu_bar(
        &mut self,
        menus: Option<Vec<Menu>>,
        window: Option<&dyn winit::window::Window>,
    ) -> bool {
        if let Some((menu_bar, hwnd)) = self.menu_bar.take() {
            super::windows_menu::detach(&menu_bar, hwnd);
        }
        let (Some(menus), Some(window)) = (menus, window) else {
            return false;
        };
        let menu_bar = muda::Menu::new();
        let items: Vec<Box<dyn IsMenuItem>> = menus
            .iter()
            .enumerate()
            .filter_map(|(index, menu)| build_submenu(menu, &format!("bar/{index}")))
            .map(|submenu| Box::new(submenu) as Box<dyn IsMenuItem>)
            .collect();
        if let Err(error) = menu_bar.append_items(&item_refs(&items)) {
            log::warn!("cranpose: the menu bar could not be built: {error}");
        }
        if let Some(hwnd) = super::windows_menu::attach(&menu_bar, window) {
            self.menu_bar = Some((menu_bar, hwnd));
        }
        false
    }

    #[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
    fn build_menu_bar(
        &mut self,
        _menus: Option<Vec<Menu>>,
        _window: Option<&dyn winit::window::Window>,
    ) -> bool {
        false
    }
}

#[cfg(feature = "robot")]
pub(crate) fn choose(tray: bool, labels: &[String]) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if !tray && menu_bar_shows(labels) {
        return choose_in_menu_bar(labels);
    }
    #[cfg(target_os = "windows")]
    if !tray {
        return super::windows_menu::choose(labels);
    }
    let surface = if tray {
        crate::menu_host::MenuSurface::Tray
    } else {
        crate::menu_host::MenuSurface::Bar
    };
    let id = with_requests(|requests| requests.id_of(surface, labels))
        .ok_or_else(|| format!("no menu item {labels:?}"))?;
    queue(NativeEvent::Menu(id));
    Ok(())
}

#[cfg(all(feature = "robot", target_os = "macos"))]
fn menu_bar_shows(labels: &[String]) -> bool {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    let (Some(mtm), Some(title)) = (MainThreadMarker::new(), labels.first()) else {
        return false;
    };
    NSApplication::sharedApplication(mtm)
        .mainMenu()
        .is_some_and(|menu| menu.itemWithTitle(&NSString::from_str(title)).is_some())
}

#[cfg(all(feature = "robot", target_os = "macos"))]
fn choose_in_menu_bar(labels: &[String]) -> Result<(), String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    let mtm = MainThreadMarker::new().ok_or("the menu bar answers on the main thread")?;
    let mut menu = NSApplication::sharedApplication(mtm)
        .mainMenu()
        .ok_or("no menu bar")?;
    let (last, parents) = labels.split_last().ok_or("no menu item named")?;
    for title in parents {
        menu = menu
            .itemWithTitle(&NSString::from_str(title))
            .and_then(|item| item.submenu())
            .ok_or_else(|| format!("no menu {title:?}"))?;
    }
    let index = menu.indexOfItemWithTitle(&NSString::from_str(last));
    if index < 0 {
        return Err(format!("no menu item {last:?}"));
    }
    menu.performActionForItemAtIndex(index);
    Ok(())
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
#[derive(Clone)]
struct HostedContent(Rc<std::cell::RefCell<dyn FnMut()>>);

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
impl PartialEq for HostedContent {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
pub(crate) fn with_window_menu_bar(content: impl FnMut() + 'static) -> impl FnMut() + 'static {
    let content = HostedContent(Rc::new(std::cell::RefCell::new(content)));
    move || MenuBarHost(content.clone())
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
#[composable(no_skip)]
fn MenuBarHost(content: HostedContent) {
    let drawn = cranpose_core::rememberMutableStateOf(|| 0_u64);
    SideEffect(move || with_requests(|requests| requests.drawn_bar = Some(drawn)));
    drawn.get();
    let menus =
        with_requests(|requests| requests.active_menu_bar().map_or_default(<[Menu]>::to_vec));
    window_menu_bar::bar_frame(Rc::new(menus), move || HostedRoot(content.clone()));
}

#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
#[composable]
fn HostedRoot(content: HostedContent) {
    (content.0.borrow_mut())();
}
