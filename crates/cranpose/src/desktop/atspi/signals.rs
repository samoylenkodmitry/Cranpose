use accesskit_atspi_common::{
    CacheEvent, DocumentEvent, Event, NodeIdOrRoot, ObjectEvent, PlatformNode, Property,
    WindowEvent,
};

use super::{
    object_id::{CACHE, ObjectId, Reference},
    root_interfaces::{CACHE_NAME, cache_item},
};
use crate::dbus::{Body, Dict, Encode, Message, Variant};

const OBJECT: &str = "org.a11y.atspi.Event.Object";

struct Details {
    kind: &'static str,
    first: i32,
    second: i32,
    any: Variant,
}

impl Details {
    fn none() -> Self {
        Self::of(Variant::new(0_u32))
    }

    const fn of(any: Variant) -> Self {
        Self {
            kind: "",
            first: 0,
            second: 0,
            any,
        }
    }

    fn kind(self, kind: &'static str) -> Self {
        Self { kind, ..self }
    }

    fn numbers(self, first: i32, second: i32) -> Self {
        Self {
            first,
            second,
            ..self
        }
    }

    fn signal(self, from: ObjectId, interface: &str, name: &str) -> Message {
        let properties = Dict(Vec::<(String, Variant)>::new());
        let body = Body::of(&(self.kind, self.first, self.second, self.any, properties));
        Message::signal(&from.path().0, interface, name, body)
    }
}

// The signal of an object that clients may now keep in their cache, or
// `None` when it is gone again.
pub(super) fn added(bus_name: &str, node: &PlatformNode) -> Option<Message> {
    let item = cache_item(bus_name, node.cache_node().ok()?);
    Some(cache_signal("AddAccessible", item))
}

fn cache_signal(name: &str, about: impl Encode) -> Message {
    Message::signal(CACHE, CACHE_NAME, name, Body::of(&(about,)))
}

// The signal of `event` in the window `window`, or `None` for an object to
// cache, whose signal `added` makes.
pub(super) fn of_event(bus_name: &str, window: usize, event: Event) -> Option<Message> {
    let object = |id| ObjectId::in_window(window, id);
    let node = |id| object(NodeIdOrRoot::Node(id));
    Some(match event {
        Event::Object { target, event } => {
            let reference = |id| object(id).at(bus_name);
            let (name, details) = object_event(reference, event);
            details.signal(object(target), OBJECT, name)
        }
        Event::Window {
            target,
            name,
            event,
        } => {
            let signal = match event {
                WindowEvent::Activated => "Activate",
                WindowEvent::Deactivated => "Deactivate",
            };
            let interface = "org.a11y.atspi.Event.Window";
            Details::of(Variant::new(name)).signal(node(target), interface, signal)
        }
        Event::Document {
            target,
            event: DocumentEvent::LoadComplete,
        } => {
            let interface = "org.a11y.atspi.Event.Document";
            Details::none().signal(node(target), interface, "LoadComplete")
        }
        Event::Cache(CacheEvent::Removed(gone)) => {
            cache_signal("RemoveAccessible", node(gone).at(bus_name))
        }
        Event::Cache(CacheEvent::Added(_)) => return None,
    })
}

fn object_event(
    reference: impl Fn(NodeIdOrRoot) -> Reference,
    event: ObjectEvent,
) -> (&'static str, Details) {
    let child = |id| Details::of(Variant::new(reference(NodeIdOrRoot::Node(id))));
    let text = |text: String| Details::of(Variant::new(text));
    match event {
        ObjectEvent::ActiveDescendantChanged(id) => ("ActiveDescendantChanged", child(id)),
        ObjectEvent::Announcement(message, politeness) => {
            let details = text(message).numbers(politeness as i32, 0);
            ("Announcement", details)
        }
        ObjectEvent::BoundsChanged(rect) => {
            let bounds = (rect.x, rect.y, rect.width, rect.height);
            ("BoundsChanged", Details::of(Variant::new(bounds)))
        }
        ObjectEvent::CaretMoved(offset) => ("TextCaretMoved", Details::none().numbers(offset, 0)),
        ObjectEvent::ChildAdded(index, id) => {
            let index = i32::try_from(index).unwrap_or(i32::MAX);
            let details = child(id).kind("add").numbers(index, 0);
            ("ChildrenChanged", details)
        }
        ObjectEvent::ChildRemoved(id) => {
            let details = child(id).kind("remove").numbers(-1, 0);
            ("ChildrenChanged", details)
        }
        ObjectEvent::PropertyChanged(property) => {
            let (kind, value) = match property {
                Property::Name(name) => ("accessible-name", Variant::new(name)),
                Property::Description(text) => ("accessible-description", Variant::new(text)),
                Property::Parent(id) => ("accessible-parent", Variant::new(reference(id))),
                Property::Role(role) => ("accessible-role", Variant::new(role as u32)),
                Property::Value(value) => ("accessible-value", Variant::new(value)),
            };
            ("PropertyChange", Details::of(value).kind(kind))
        }
        ObjectEvent::SelectionChanged => ("SelectionChanged", Details::none()),
        ObjectEvent::StateChanged(state, on) => {
            let details = Details::none().kind(state.to_static_str());
            ("StateChanged", details.numbers(i32::from(on), 0))
        }
        ObjectEvent::TextInserted {
            start_index,
            length,
            content,
        } => {
            let details = text(content).kind("insert").numbers(start_index, length);
            ("TextChanged", details)
        }
        ObjectEvent::TextRemoved {
            start_index,
            length,
            content,
        } => {
            let details = text(content).kind("delete").numbers(start_index, length);
            ("TextChanged", details)
        }
        ObjectEvent::TextSelectionChanged => ("TextSelectionChanged", Details::none()),
    }
}
