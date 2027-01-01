//! The desktop shell owns the Linux notification connection. Open it on first use.
mod content;
mod session;

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock, mpsc},
    thread,
};

use cranpose_services::{
    Notifier, NotifierRef, NotifyRequest, desktop_notifier, set_platform_notifier,
};
use session::Session;

use crate::dbus::Message;

enum Event {
    Post(NotifyRequest),
    Cancel(String),
    Received(Message),
    Disconnected,
    Stop,
}

struct LinuxNotifications {
    events: OnceLock<Option<mpsc::Sender<Event>>>,
    fallback: NotifierRef,
}

pub(super) fn register() {
    set_platform_notifier(Arc::new(LinuxNotifications {
        events: OnceLock::new(),
        fallback: desktop_notifier(),
    }));
}

impl LinuxNotifications {
    fn start(&self) -> Option<mpsc::Sender<Event>> {
        let (send, receive) = mpsc::channel();
        let incoming = send.clone();
        let fallback = Arc::clone(&self.fallback);
        thread::Builder::new()
            .name("cranpose-notifications".into())
            .spawn(move || {
                serve(receive, &incoming, fallback.as_ref());
            })
            .ok()?;
        Some(send)
    }
}

impl Notifier for LinuxNotifications {
    fn sound_directory(&self) -> Option<PathBuf> {
        self.fallback.sound_directory()
    }
    fn request_permission(&self) {
        self.fallback.request_permission();
    }
    fn allowed(&self) -> bool {
        self.fallback.allowed()
    }
    fn notify(&self, request: NotifyRequest) {
        let Some(send) = self.events.get_or_init(|| self.start()) else {
            self.fallback.notify(request);
            return;
        };
        if let Err(mpsc::SendError(Event::Post(failed))) = send.send(Event::Post(request)) {
            self.fallback.notify(failed);
        }
    }
    fn cancel(&self, id: &str) {
        // The fallback showed what a session that failed could not.
        if let Some(events) = self.events.get()
            && !events
                .as_ref()
                .is_some_and(|send| send.send(Event::Cancel(id.to_owned())).is_ok())
        {
            self.fallback.cancel(id);
        }
    }
}

impl Drop for LinuxNotifications {
    fn drop(&mut self) {
        if let Some(Some(send)) = self.events.get()
            && send.send(Event::Stop).is_err()
        {
            log::debug!("the notification session had ended by itself");
        }
    }
}

// Posts and responses share one queue. Nothing on the UI thread waits for a bus reply.
fn serve(receive: mpsc::Receiver<Event>, send: &mpsc::Sender<Event>, fallback: &dyn Notifier) {
    let mut current = None;
    for event in receive {
        match event {
            Event::Stop => break,
            Event::Disconnected => current = None,
            Event::Post(request) => {
                if current.is_none() {
                    current = Session::open(send.clone()).ok();
                }
                if let Some(session) = &mut current {
                    session.post(request, fallback);
                } else {
                    fallback.notify(request);
                }
            }
            Event::Cancel(id) => {
                if let Some(session) = &mut current {
                    session.cancel(&id);
                } else {
                    fallback.cancel(&id);
                }
            }
            Event::Received(message) => {
                if let Some(session) = &mut current {
                    session.receive(&message, fallback);
                }
            }
        }
    }
}
