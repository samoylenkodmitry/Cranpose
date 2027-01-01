//! One session-bus connection handles both the replies to Notify and its signals.
use std::{sync::mpsc, thread};

use cranpose_core::collections::map::HashMap;
use cranpose_services::{Notifier, NotifyRequest};

use super::{
    Event,
    content::{Routes, content},
};
use crate::dbus::{Body, BusAddress, BusError, Connection, Destination, Kind, Message, Sender};

const SERVICE: Destination<'static> = Destination {
    name: "org.freedesktop.Notifications",
    path: "/org/freedesktop/Notifications",
    interface: "org.freedesktop.Notifications",
};
const BUS: &str = "org.freedesktop.DBus";

enum Next {
    Display,
    Replace(NotifyRequest),
    Cancel,
}

struct Pending {
    id: String,
    routes: Routes,
    next: Next,
}

struct Visible {
    id: String,
    routes: Routes,
}

pub(super) struct Session {
    out: Sender,
    owner: String,
    capabilities: Vec<String>,
    pending: HashMap<u32, Pending>,
    visible: HashMap<u32, Visible>,
}

impl Session {
    pub(super) fn open(events: mpsc::Sender<Event>) -> Result<Self, BusError> {
        let mut connection = Connection::open(&BusAddress::session())?;
        connection.subscribe(&format!(
            "type='signal',sender='{BUS}',interface='{BUS}',member='NameOwnerChanged',arg0='{}'",
            SERVICE.name
        ))?;
        let reply = connection.call(SERVICE, "GetCapabilities", &())?;
        let (capabilities,) = reply.read()?;
        let owner = reply
            .sender
            .filter(|name| name.starts_with(':'))
            .ok_or_else(|| BusError::Handshake("Missing notification service owner".into()))?;
        connection.subscribe(&format!(
            "type='signal',sender='{owner}',interface='{}',path='{}'",
            SERVICE.interface, SERVICE.path
        ))?;
        let out = connection.sender();
        let service = owner.clone();
        thread::Builder::new()
            .name("cranpose-notification-events".into())
            .spawn(move || {
                listen(connection, &service, &events);
            })?;
        Ok(Self {
            out,
            owner,
            capabilities,
            pending: HashMap::default(),
            visible: HashMap::default(),
        })
    }

    fn server(&self) -> Destination<'_> {
        Destination {
            name: &self.owner,
            ..SERVICE
        }
    }

    pub(super) fn post(&mut self, mut request: NotifyRequest, fallback: &dyn Notifier) {
        if let Some(pending) = self.pending.values_mut().find(|item| item.id == request.id) {
            pending.next = Next::Replace(request);
            return;
        }
        let id = std::mem::take(&mut request.id);
        let replaces = self.server_id(&id).unwrap_or_default();
        let prepared = content(request, replaces, &self.capabilities, fallback);
        if let Ok(serial) = self.out.call(self.server(), "Notify", prepared.body) {
            self.pending.insert(
                serial,
                Pending {
                    id,
                    routes: prepared.routes,
                    next: Next::Display,
                },
            );
        }
    }

    fn server_id(&self, id: &str) -> Option<u32> {
        self.visible
            .iter()
            .find_map(|(&remote, shown)| (shown.id == id).then_some(remote))
    }

    pub(super) fn cancel(&mut self, id: &str) {
        if let Some(pending) = self.pending.values_mut().find(|item| item.id == id) {
            pending.next = Next::Cancel;
        }
        if let Some(remote) = self.server_id(id) {
            self.close(remote);
        }
    }

    fn close(&mut self, remote: u32) {
        self.visible.remove(&remote);
        let body = Body::of(&(remote,));
        if let Err(error) = self.out.call(self.server(), "CloseNotification", body) {
            log::warn!("closing a notification failed: {error}");
        }
    }

    fn posted(&mut self, message: &Message, fallback: &dyn Notifier) {
        let Some(serial) = message.reply_to else {
            return;
        };
        let Some(pending) = self.pending.remove(&serial) else {
            return;
        };
        if message.kind == Kind::Return
            && let Ok((remote,)) = message.read::<(u32,)>()
            && remote != 0
        {
            if matches!(pending.next, Next::Cancel) {
                self.close(remote);
                return;
            }
            self.visible.insert(
                remote,
                Visible {
                    id: pending.id,
                    routes: pending.routes,
                },
            );
        }
        if let Next::Replace(next) = pending.next {
            self.post(next, fallback);
        }
    }

    pub(super) fn receive(&mut self, message: &Message, fallback: &dyn Notifier) {
        if message.sender.as_deref() != Some(self.owner.as_str()) {
            return;
        }
        match message.kind {
            Kind::Return | Kind::Error => self.posted(message, fallback),
            Kind::Signal
                if message.path.as_deref() == Some(SERVICE.path)
                    && message.interface.as_deref() == Some(SERVICE.interface) =>
            {
                self.signal(message);
            }
            _ => {}
        }
    }

    fn signal(&mut self, message: &Message) {
        if message.member.as_deref() == Some("NotificationClosed") {
            if let Ok((remote, _)) = message.read::<(u32, u32)>() {
                self.visible.remove(&remote);
            }
            return;
        }
        let Ok((remote, value)) = message.read::<(u32, &str)>() else {
            return;
        };
        let Some(shown) = self.visible.get(&remote) else {
            return;
        };
        if self.pending.values().any(|item| item.id == shown.id) {
            return;
        }
        let acted = match message.member.as_deref() {
            Some("ActionInvoked") => shown.routes.invoke(&shown.id, value),
            Some("NotificationReplied") => shown.routes.reply(&shown.id, value),
            _ => false,
        };
        if acted {
            self.close(remote);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.out.close();
    }
}

fn listen(mut connection: Connection, owner: &str, events: &mpsc::Sender<Event>) {
    while let Ok(message) = connection.next() {
        if message.sender.as_deref() == Some(BUS)
            && message.is(BUS, "NameOwnerChanged")
            && let Ok((name, previous, _)) = message.read::<(&str, &str, &str)>()
            && name == SERVICE.name
            && previous == owner
        {
            break;
        }
        if message.sender.as_deref() == Some(owner)
            && events.send(Event::Received(message)).is_err()
        {
            return;
        }
    }
    if events.send(Event::Disconnected).is_err() {
        log::debug!("the notification session had ended before its connection");
    }
}
