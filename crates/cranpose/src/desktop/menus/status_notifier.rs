//! The tray icon on Linux: a StatusNotifierItem on the session bus, which the
//! panel reads and draws. GNOME draws it with the AppIndicator extension.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cranpose_ui::ImageBitmap;

use crate::{
    dbus::{
        Body, BusAddress, BusError, Connection, Destination, Dict, Kind, Message, ObjectPath,
        Sender, Variant, answer, answer_above,
    },
    menu_host::TraySpec,
};

#[path = "status_notifier_interfaces.rs"]
mod interfaces;
#[path = "tray_menu.rs"]
mod tray_menu;

use tray_menu::{MenuChange, TrayMenu};

const ITEM_PATH: &str = "/StatusNotifierItem";
const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const MENU_INTERFACE: &str = "com.canonical.dbusmenu";

// The panel, which lists the tray icons.
const WATCHER: Destination<'static> = Destination {
    name: "org.kde.StatusNotifierWatcher",
    path: "/StatusNotifierWatcher",
    interface: "org.kde.StatusNotifierWatcher",
};
const WATCHER_STARTS: &str = "type='signal',sender='org.freedesktop.DBus',\
    interface='org.freedesktop.DBus',member='NameOwnerChanged',\
    arg0='org.kde.StatusNotifierWatcher'";

// The width, the height and the pixels, each with its alpha in the first byte.
type Picture = (i32, i32, Vec<u8>);

// What the thread of the bus shows to the panel.
struct Shown {
    id: String,
    picture: Picture,
    tooltip: String,
    takes_clicks: bool,
    menu: Arc<TrayMenu>,
}

enum Bus {
    Opening,
    Open(Sender),
    Closed,
}

struct Item {
    shown: Mutex<Shown>,
    bus: Mutex<Bus>,
}

impl Item {
    fn shown(&self) -> MutexGuard<'_, Shown> {
        lock(&self.shown)
    }

    fn is_closed(&self) -> bool {
        matches!(*lock(&self.bus), Bus::Closed)
    }

    // Says whether the icon still shows.
    fn open(&self, sender: Sender) -> bool {
        let mut bus = lock(&self.bus);
        let shows = !matches!(*bus, Bus::Closed);
        if shows {
            *bus = Bus::Open(sender);
        }
        shows
    }
}

pub(super) struct TrayIcon {
    item: Arc<Item>,
    icon: ImageBitmap,
}

impl TrayIcon {
    pub(super) fn new(spec: &TraySpec) -> Option<Self> {
        Self::on_bus(BusAddress::session(), spec)
            .map_err(|error| log::warn!("cranpose: the tray icon could not show: {error}"))
            .ok()
    }

    fn on_bus(address: BusAddress, spec: &TraySpec) -> std::io::Result<Self> {
        let item = Arc::new(Item {
            shown: Mutex::new(Shown {
                id: app_id(),
                picture: picture(&spec.icon),
                tooltip: spec.tooltip.clone(),
                takes_clicks: spec.on_action.is_some(),
                menu: Arc::new(TrayMenu::new(&spec.menu)),
            }),
            bus: Mutex::new(Bus::Opening),
        });
        let served = Arc::clone(&item);
        std::thread::Builder::new()
            .name("cranpose-tray".into())
            .spawn(move || {
                if let Err(error) = serve(&address, &served)
                    && !served.is_closed()
                {
                    log::warn!("cranpose: the tray icon lost the session bus: {error}");
                }
            })?;
        Ok(Self {
            item,
            icon: spec.icon.clone(),
        })
    }

    pub(super) fn show(&mut self, spec: &TraySpec) {
        let mut changes = Vec::new();
        {
            let mut shown = self.item.shown();
            if self.icon != spec.icon {
                self.icon = spec.icon.clone();
                shown.picture = picture(&spec.icon);
                changes.push(of_item("NewIcon"));
            }
            if shown.tooltip != spec.tooltip {
                shown.tooltip.clone_from(&spec.tooltip);
                changes.extend([of_item("NewTitle"), of_item("NewToolTip")]);
            }
            if shown.takes_clicks != spec.on_action.is_some() {
                shown.takes_clicks = spec.on_action.is_some();
                changes.push(item_is_menu(&shown));
            }
            if let Some((menu, change)) = shown.menu.replaced(&spec.menu) {
                shown.menu = Arc::new(menu);
                changes.push(of_menu(change));
            }
        }
        // A panel that comes later reads the state as it is then.
        let bus = match &*lock(&self.item.bus) {
            Bus::Open(bus) => bus.clone(),
            Bus::Opening | Bus::Closed => return,
        };
        for change in changes {
            if let Err(error) = bus.send(&change) {
                log::warn!("cranpose: the tray icon could not change: {error}");
                return;
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let bus = std::mem::replace(&mut *lock(&self.item.bus), Bus::Closed);
        if let Bus::Open(bus) = bus {
            bus.close();
        }
    }
}

// Answers the panel until the connection ends.
fn serve(address: &BusAddress, item: &Item) -> Result<(), BusError> {
    let mut connection = Connection::open(address)?;
    connection.subscribe(WATCHER_STARTS)?;
    let bus = connection.sender();
    if !item.open(bus.clone()) {
        return Ok(());
    }
    register(&connection)?;
    loop {
        let message = connection.next()?;
        match message.kind {
            Kind::Call => {
                let reply = match message.path.as_deref() {
                    Some(ITEM_PATH) => answer(&message, item, &[&interfaces::ITEM]),
                    Some(MENU_PATH) => answer(&message, item, &[&interfaces::MENU]),
                    _ => answer_above(&message, [ITEM_PATH, MENU_PATH]),
                };
                if message.wants_reply {
                    bus.send(&reply)?;
                }
            }
            Kind::Signal if message.is("org.freedesktop.DBus", "NameOwnerChanged") => {
                // Any client may send this signal with other arguments.
                if let Ok((_, _, owner)) = message.read::<(&str, &str, &str)>()
                    && !owner.is_empty()
                {
                    register(&connection)?;
                }
            }
            Kind::Error => log::info!(
                "cranpose: no panel shows the tray icon now: {}",
                message.error.as_deref().unwrap_or_default()
            ),
            Kind::Signal | Kind::Return => {}
        }
    }
}

// The answer comes as a message among the others, because the panel may ask
// for the icon before it answers.
fn register(connection: &Connection) -> Result<(), BusError> {
    let name = Body::of(&(connection.name(),));
    connection.send_call(WATCHER, "RegisterStatusNotifierItem", name)?;
    Ok(())
}

// A panel keeps the person's choice about an icon under this name.
fn app_id() -> String {
    cranpose_services::application_id().unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
            .unwrap_or_default()
    })
}

fn picture(icon: &ImageBitmap) -> Picture {
    let mut pixels = icon.rgba8_pixels().into_owned();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.rotate_right(1);
    }
    let side = |length: u32| i32::try_from(length).unwrap_or(i32::MAX);
    (side(icon.width()), side(icon.height()), pixels)
}

fn of_item(signal: &str) -> Message {
    Message::signal(ITEM_PATH, ITEM_INTERFACE, signal, Body::default())
}

fn item_is_menu(shown: &Shown) -> Message {
    let changed = Dict(vec![("ItemIsMenu", Variant::new(!shown.takes_clicks))]);
    let body = Body::of(&(ITEM_INTERFACE, changed, Vec::<&str>::new()));
    let interface = "org.freedesktop.DBus.Properties";
    Message::signal(ITEM_PATH, interface, "PropertiesChanged", body)
}

fn of_menu(change: MenuChange) -> Message {
    let (signal, body) = match change {
        MenuChange::Lines(lines) => {
            let removed = Vec::<(i32, Vec<&str>)>::new();
            ("ItemsPropertiesUpdated", Body::of(&(lines, removed)))
        }
        MenuChange::Layout { revision } => ("LayoutUpdated", Body::of(&(revision, 0_i32))),
    };
    Message::signal(MENU_PATH, MENU_INTERFACE, signal, body)
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "tests/status_notifier.rs"]
mod tests;
