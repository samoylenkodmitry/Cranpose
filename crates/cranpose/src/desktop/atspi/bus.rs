use std::{
    io,
    sync::{
        Arc, RwLock,
        mpsc::{self, Receiver},
    },
};

use accesskit_atspi_common::{
    Adapter, AdapterCallback, AppContext, CacheEvent, Event, FullNodeId, InterfaceSet,
    PlatformNode, PlatformRoot,
};
use atspi_common::Interface;

use super::{
    object_id::{ObjectId, Reference},
    objects::Objects,
    signals,
};
use crate::dbus::{BusAddress, BusError, Connection, Destination, Kind, Sender};

// The accessibility bus while a client wants the app's objects. Two threads
// serve it: one answers calls and one sends the signals.
pub(super) struct AccessibilityBus {
    connection: Sender,
    news: News,
}

impl AccessibilityBus {
    pub(super) fn join(
        session: &mut Connection,
        app: &Arc<RwLock<AppContext>>,
    ) -> Result<Self, BusError> {
        let address = match BusAddress::of("AT_SPI_BUS_ADDRESS") {
            Some(address) => address,
            None => {
                let bus = Destination {
                    name: "org.a11y.Bus",
                    path: "/org/a11y/bus",
                    interface: "org.a11y.Bus",
                };
                let (address,): (String,) = session.call(bus, "GetAddress", &())?.read()?;
                BusAddress::new(address)
            }
        };
        let mut connection = Connection::open(&address)?;
        let registry = Destination {
            name: "org.a11y.atspi.Registry",
            path: "/org/a11y/atspi/accessible/root",
            interface: "org.a11y.atspi.Socket",
        };
        let bus_name = connection.name().to_owned();
        let root = ObjectId::Root.at(&bus_name);
        let (desktop,): (Reference,) = connection.call(registry, "Embed", &(root,))?.read()?;

        let objects = Arc::new(Objects::new(bus_name, desktop, PlatformRoot::new(app)));
        let (queue, waiting) = mpsc::channel();
        let sender = connection.sender();
        let speaker = connection.sender();
        let answering = Arc::clone(&objects);
        let speaking = Arc::clone(&objects);
        spawn("cranpose-a11y-calls", move || {
            answer_calls(connection, &answering);
        })?;
        spawn("cranpose-a11y-news", move || {
            tell(&speaker, &speaking, &waiting);
        })?;
        Ok(Self {
            connection: sender,
            news: News { objects, queue },
        })
    }

    pub(super) fn news(&self) -> News {
        self.news.clone()
    }
}

impl Drop for AccessibilityBus {
    fn drop(&mut self) {
        self.connection.close();
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .map(|_| ())
}

// Answers the clients until the connection ends.
fn answer_calls(mut connection: Connection, objects: &Objects) {
    let sender = connection.sender();
    while let Ok(message) = connection.next() {
        if message.kind != Kind::Call {
            continue;
        }
        let reply = objects.reply(&message);
        if message.wants_reply && sender.send(&reply).is_err() {
            return;
        }
    }
}

// Sends what the windows report until the last one is gone or the connection
// ends.
fn tell(connection: &Sender, objects: &Objects, waiting: &Receiver<Item>) {
    for item in waiting {
        let signal = match item {
            Item::Added(node) => signals::added(&objects.bus_name, &node),
            Item::Event { window, event } => signals::of_event(&objects.bus_name, window, event),
        };
        if signal.is_some_and(|signal| connection.send(&signal).is_err()) {
            return;
        }
    }
}

// One thing to tell the clients. A node is asked what it is on the thread
// that tells it, because its tree is locked while it reports.
enum Item {
    Added(PlatformNode),
    Event { window: usize, event: Event },
}

#[derive(Clone)]
pub(super) struct News {
    objects: Arc<Objects>,
    queue: mpsc::Sender<Item>,
}

impl News {
    fn send(&self, item: Item) {
        if self.queue.send(item).is_err() {
            log::trace!("the accessibility bus is gone");
        }
    }
}

// A node says itself which interfaces it has now, so only its coming and
// going counts here.
impl AdapterCallback for News {
    fn register_interfaces(&self, window: &Adapter, id: FullNodeId, interfaces: InterfaceSet) {
        if interfaces.contains(Interface::Accessible) {
            self.objects.add(window.platform_node(id));
        }
    }

    fn unregister_interfaces(&self, window: &Adapter, id: FullNodeId, interfaces: InterfaceSet) {
        if interfaces.contains(Interface::Accessible) {
            self.objects.remove(window.id(), id);
        }
    }

    fn emit_event(&self, window: &Adapter, event: Event) {
        self.send(match event {
            Event::Cache(CacheEvent::Added(id)) => Item::Added(window.platform_node(id)),
            event => Item::Event {
                window: window.id(),
                event,
            },
        });
    }
}
