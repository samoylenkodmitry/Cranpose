use super::{
    super::{EVENTS, NativeEvent},
    *,
};
use crate::{
    dbus::{Decoder, decode::Received},
    menu_host::{CheckItem, Menu, MenuEntry, MenuItem},
};

type Properties<'a> = Dict<&'a str, Received<'a>>;
type Line<'a> = (i32, Properties<'a>, Vec<Received<'a>>);
type ChangedLines<'a> = Vec<(i32, Properties<'a>)>;
type RemovedProperties<'a> = Vec<(i32, Vec<&'a str>)>;

// The side of the panel: it lists the tray icons and reads each one.
struct Panel {
    connection: Connection,
    icon: String,
}

impl Panel {
    fn start() -> Self {
        let mut connection = Connection::open(&BusAddress::session()).expect("the session bus");
        assert!(connection.request_name(WATCHER.name).expect("a name"));
        let call = next(&mut connection, |message| {
            message.member.as_deref() == Some("RegisterStatusNotifierItem")
        });
        let (icon,): (String,) = call.read().expect("the name of the icon");
        connection
            .subscribe(&format!("type='signal',sender='{icon}'"))
            .expect("the signals of the icon");
        Self { connection, icon }
    }

    fn call(
        &mut self,
        path: &str,
        interface: &str,
        member: &str,
        arguments: &impl crate::dbus::Encode,
    ) -> Result<Message, BusError> {
        let to = Destination {
            name: &self.icon,
            path,
            interface,
        };
        self.connection.call(to, member, arguments)
    }

    fn item(&mut self, property: &str) -> Message {
        let arguments = (ITEM_INTERFACE, property);
        self.call(
            ITEM_PATH,
            "org.freedesktop.DBus.Properties",
            "Get",
            &arguments,
        )
        .expect(property)
    }

    fn menu(&mut self) -> Message {
        let arguments = (0_i32, -1_i32, Vec::<&str>::new());
        self.call(MENU_PATH, MENU_INTERFACE, "GetLayout", &arguments)
            .expect("the menu")
    }

    fn click(&mut self, line: i32) -> Result<Message, BusError> {
        let arguments = (line, "clicked", Variant::new(0_i32), 0_u32);
        self.call(MENU_PATH, MENU_INTERFACE, "Event", &arguments)
    }

    fn signal(&mut self) -> Message {
        next(&mut self.connection, |message| message.kind == Kind::Signal)
    }
}

fn next(connection: &mut Connection, wanted: impl Fn(&Message) -> bool) -> Message {
    loop {
        let message = connection.next().expect("a message");
        if wanted(&message) {
            return message;
        }
    }
}

fn held(message: &Message) -> Received<'_> {
    message.read::<(Received<'_>,)>().expect("a variant").0
}

fn line<'a>(read: &mut Decoder<'a>) -> Line<'a> {
    read.read().expect("a line of the menu")
}

fn below<'a>(line: &Line<'a>) -> Vec<Line<'a>> {
    let lines = line.2.iter();
    lines.map(|line| line.get().expect("a line")).collect()
}

fn property<'a, T: crate::dbus::decode::Decode<'a>>(line: &Line<'a>, name: &str) -> T {
    let mut properties = line.1.0.iter();
    let (_, value) = properties.find(|(key, _)| *key == name).expect(name);
    value.get().expect(name)
}

fn clicked() -> Vec<String> {
    let events = std::mem::take(&mut *lock(&EVENTS));
    let paths = events.into_iter().filter_map(|event| match event {
        NativeEvent::Menu(path) => Some(path),
        _ => None,
    });
    paths.collect()
}

fn spec(menu: Vec<MenuEntry>) -> TraySpec {
    let icon = ImageBitmap::from_rgba8(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).expect("an icon");
    TraySpec::new(icon, "Tray test").menu(menu)
}

fn sound(checked: bool) -> MenuEntry {
    MenuEntry::Check(CheckItem::new("Sound", checked, |_| {}))
}

// Runs under `just session-bus`, which provides a disposable session bus.
#[test]
#[ignore = "requires a session bus"]
fn a_panel_reads_the_icon_and_a_click_in_its_menu_reaches_the_app() {
    let open = MenuEntry::Item(MenuItem::new("&Open my_file && go", || {}));
    let more =
        MenuEntry::Submenu(Menu::new("More").item(MenuItem::new("Off", || {}).enabled(false)));
    let entries = vec![open.clone(), sound(false), MenuEntry::Separator, more];
    // The icon waits for a panel that starts after the app.
    let mut tray = TrayIcon::new(&spec(entries.clone())).expect("a tray icon");
    let mut panel = Panel::start();

    let reply = panel.item("IconPixmap");
    let pictures: Vec<Picture> = held(&reply).get().expect("the pictures");
    assert_eq!(pictures, [(2, 1, vec![4, 1, 2, 3, 8, 5, 6, 7])]);
    assert_eq!(held(&panel.item("Title")).get(), Some("Tray test"));
    assert_eq!(held(&panel.item("ItemIsMenu")).get(), Some(true));
    let activate = panel.call(ITEM_PATH, ITEM_INTERFACE, "Activate", &(0_i32, 0_i32));
    assert!(activate.is_err(), "the panel opens the menu on this answer");

    let reply = panel.menu();
    let mut read = reply.arguments();
    let _: u32 = read.read().expect("a revision");
    let lines = below(&line(&mut read));
    assert_eq!(property::<&str>(&lines[0], "label"), "_Open my__file & go");
    assert_eq!(property::<i32>(&lines[1], "toggle-state"), 0);
    assert_eq!(property::<&str>(&lines[2], "type"), "separator");
    assert_eq!(property::<&str>(&lines[3], "children-display"), "submenu");
    let off = below(&lines[3]);
    assert!(!property::<bool>(&off[0], "enabled"));
    let (open_id, sound_id, off_id) = (lines[0].0, lines[1].0, off[0].0);
    panel.click(sound_id).expect("a click on an item");
    panel.click(off_id).expect("a click on a disabled item");
    assert_eq!(clicked(), ["tray/1"]);

    // The open menu keeps its items when one of them changes.
    let mut changed = entries;
    changed[1] = sound(true);
    tray.show(&spec(changed));
    let signal = panel.signal();
    assert_eq!(signal.member.as_deref(), Some("ItemsPropertiesUpdated"));
    let (lines, _): (ChangedLines<'_>, RemovedProperties<'_>) =
        signal.read().expect("the changed items");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].0, sound_id);
    let mut properties = lines[0].1.0.iter();
    let state = properties.find(|(name, _)| *name == "toggle-state");
    assert_eq!(state.expect("the mark").1.get(), Some(1_i32));

    // A click on an item of an older menu runs nothing of the new one.
    tray.show(&spec(vec![sound(true), open]));
    let signal = panel.signal();
    assert_eq!(signal.member.as_deref(), Some("LayoutUpdated"));
    assert!(panel.click(open_id).is_err());
    assert_eq!(clicked(), Vec::<String>::new());
    let reply = panel.menu();
    let mut read = reply.arguments();
    let _: u32 = read.read().expect("a revision");
    let lines = below(&line(&mut read));
    panel.click(lines[1].0).expect("a click on an item");
    assert_eq!(clicked(), ["tray/1"]);

    // A client may send any signal straight to the icon.
    let mut forged = Message::signal(
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameOwnerChanged",
        Body::of(&(1_i32,)),
    );
    forged.destination = Some(panel.icon.clone());
    panel.connection.sender().send(&forged).expect("a signal");
    assert_eq!(held(&panel.item("Title")).get(), Some("Tray test"));

    let left = format!(
        "type='signal',member='NameOwnerChanged',arg0='{}'",
        panel.icon
    );
    panel.connection.subscribe(&left).expect("a subscription");
    drop(tray);
    let signal = panel.signal();
    let (_, _, owner): (&str, &str, &str) = signal.read().expect("the owner of the name");
    assert_eq!(owner, "", "the icon leaves with its connection");
}
