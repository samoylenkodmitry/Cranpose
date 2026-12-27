use std::collections::BTreeSet;

use super::{
    decode::{Decoder, Malformed, Received, complete_types},
    encode::{Dict, Variant},
    message::{Body, Kind, Message},
};

const INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const PEER: &str = "org.freedesktop.DBus.Peer";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    ReadWrite,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Told,
    #[cfg(any(feature = "media-backend", test))]
    Silent,
}

pub(crate) enum Member {
    Method {
        name: &'static str,
        takes: &'static str,
        gives: &'static str,
    },
    Property {
        name: &'static str,
        holds: &'static str,
        access: Access,
        change: Change,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    name: &'static str,
    message: String,
}

impl Refusal {
    pub(crate) fn failed(message: &str) -> Self {
        Self {
            name: "org.freedesktop.DBus.Error.Failed",
            message: message.to_owned(),
        }
    }

    pub(crate) fn invalid(message: &str) -> Self {
        Self {
            name: "org.freedesktop.DBus.Error.InvalidArgs",
            message: message.to_owned(),
        }
    }

    pub(crate) fn unsupported(message: &str) -> Self {
        Self {
            name: "org.freedesktop.DBus.Error.NotSupported",
            message: message.to_owned(),
        }
    }

    pub(crate) fn unknown_object(path: &str) -> Self {
        Self {
            name: "org.freedesktop.DBus.Error.UnknownObject",
            message: format!("Unknown object '{path}'"),
        }
    }

    pub(crate) fn unknown_interface(interface: &str) -> Self {
        Self {
            name: "org.freedesktop.DBus.Error.UnknownInterface",
            message: format!("Unknown interface '{interface}'"),
        }
    }

    pub(crate) fn unknown_method(member: &str) -> Self {
        Self {
            name: "org.freedesktop.DBus.Error.UnknownMethod",
            message: format!("Unknown method '{member}'"),
        }
    }

    pub(crate) fn unknown_property(property: &str) -> Self {
        Self {
            name: "org.freedesktop.DBus.Error.UnknownProperty",
            message: format!("Unknown property '{property}'"),
        }
    }

    fn read_only(property: &str) -> Self {
        Self {
            name: "org.freedesktop.DBus.Error.PropertyReadOnly",
            message: format!("Property '{property}' is read-only"),
        }
    }
}

impl From<Malformed> for Refusal {
    fn from(malformed: Malformed) -> Self {
        Self::invalid(&malformed.to_string())
    }
}

pub(crate) type Answer = Result<Body, Refusal>;

// An interface of the objects of type `T`. Its functions see only members of
// the list `members`, and `call` only arguments of the listed signature.
pub(crate) struct Interface<T> {
    pub(crate) name: &'static str,
    pub(crate) members: &'static [Member],
    pub(crate) call: fn(&T, &str, &mut Decoder<'_>) -> Answer,
    pub(crate) get: fn(&T, &str) -> Result<Variant, Refusal>,
    pub(crate) set: fn(&T, &str, Received<'_>) -> Result<(), Refusal>,
}

impl<T> Interface<T> {
    fn property(&self, property: &str) -> Result<Access, Refusal> {
        self.members
            .iter()
            .find_map(|member| match member {
                Member::Property { name, access, .. } if *name == property => Some(*access),
                _ => None,
            })
            .ok_or_else(|| Refusal::unknown_property(property))
    }

    fn method(&self, method: &str) -> Option<&'static str> {
        self.members.iter().find_map(|member| match member {
            Member::Method { name, takes, .. } if *name == method => Some(*takes),
            _ => None,
        })
    }

    fn run(&self, call: &Message, method: &str, object: &T) -> Answer {
        let takes = self
            .method(method)
            .ok_or_else(|| Refusal::unknown_method(method))?;
        if call.signature() != takes {
            return Err(Refusal::invalid(&format!(
                "{method} takes the arguments '{takes}' and not '{}'",
                call.signature()
            )));
        }
        (self.call)(object, method, &mut call.arguments())
    }
}

pub(crate) fn answer<T>(call: &Message, object: &T, interfaces: &[&Interface<T>]) -> Message {
    reply(call, answered(call, object, interfaces, &BTreeSet::new()))
}

fn reply(call: &Message, answer: Answer) -> Message {
    match answer {
        Ok(body) => replied(call, Kind::Return, body),
        Err(refusal) => refused(call, &refusal),
    }
}

pub(crate) fn refused(call: &Message, refusal: &Refusal) -> Message {
    Message {
        error: Some(refusal.name.to_owned()),
        ..replied(call, Kind::Error, Body::of(&(refusal.message.as_str(),)))
    }
}

// The reply to `call` where no object is. A client that walks the objects
// from the root of their tree finds the way to the paths `served`.
pub(crate) fn answer_above<'p>(
    call: &Message,
    served: impl IntoIterator<Item = &'p str>,
) -> Message {
    let path = call.path.as_deref().unwrap_or_default();
    let above = path.trim_end_matches('/');
    let below: BTreeSet<&str> = served
        .into_iter()
        .filter_map(|served| served.strip_prefix(above)?.strip_prefix('/'))
        .filter_map(|rest| rest.split('/').next())
        .collect();
    if below.is_empty() {
        return refused(call, &Refusal::unknown_object(path));
    }
    reply(call, answered(call, &(), &[], &below))
}

fn replied(call: &Message, kind: Kind, body: Body) -> Message {
    Message {
        reply_to: Some(call.serial),
        destination: call.sender.clone(),
        ..Message::new(kind, body)
    }
}

fn answered<T>(
    call: &Message,
    object: &T,
    interfaces: &[&Interface<T>],
    children: &BTreeSet<&str>,
) -> Answer {
    let member = call.member.as_deref().unwrap_or_default();
    let find = |name: &str| {
        interfaces
            .iter()
            .find(|interface| interface.name == name)
            .ok_or_else(|| Refusal::unknown_interface(name))
    };
    let interface = match call.interface.as_deref() {
        Some(PROPERTIES) => return properties(call, member, object, find),
        Some(INTROSPECTABLE) if member == "Introspect" => {
            return Ok(Body::of(&(introspection(interfaces, children),)));
        }
        Some(PEER) if member == "Ping" => return Ok(Body::default()),
        Some(PEER) if member == "GetMachineId" => return machine_id(),
        Some(INTROSPECTABLE | PEER) => return Err(Refusal::unknown_method(member)),
        Some(name) => find(name)?,
        // A call may leave the interface out: any one with the method does.
        None => interfaces
            .iter()
            .find(|interface| interface.method(member).is_some())
            .ok_or_else(|| Refusal::unknown_method(member))?,
    };
    interface.run(call, member, object)
}

fn properties<'i, T: 'i>(
    call: &Message,
    member: &str,
    object: &T,
    find: impl Fn(&str) -> Result<&'i &'i Interface<T>, Refusal>,
) -> Answer {
    match member {
        "Get" => {
            let (interface, property): (&str, &str) = call.read()?;
            let interface = find(interface)?;
            interface.property(property)?;
            Ok(Body::of(&((interface.get)(object, property)?,)))
        }
        "GetAll" => {
            let (interface,): (&str,) = call.read()?;
            let interface = find(interface)?;
            // A property that has no value now is left out.
            let values = interface.members.iter().filter_map(|member| match member {
                Member::Property { name, .. } => Some((*name, (interface.get)(object, name).ok()?)),
                Member::Method { .. } => None,
            });
            Ok(Body::of(&(Dict(values.collect()),)))
        }
        "Set" => {
            let (interface, property, value): (&str, &str, Received<'_>) = call.read()?;
            let interface = find(interface)?;
            if interface.property(property)? == Access::Read {
                return Err(Refusal::read_only(property));
            }
            (interface.set)(object, property, value).map(|()| Body::default())
        }
        _ => Err(Refusal::unknown_method(member)),
    }
}

fn machine_id() -> Answer {
    std::fs::read_to_string("/etc/machine-id")
        .map(|id| Body::of(&(id.trim(),)))
        .map_err(|error| Refusal::failed(&format!("no machine id: {error}")))
}

fn introspection<T>(interfaces: &[&Interface<T>], children: &BTreeSet<&str>) -> String {
    let mut xml = String::from(
        "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" \
         \"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n<node>\n",
    );
    let mut push = |parts: &[&str]| parts.iter().for_each(|part| xml.push_str(part));
    for (name, members) in interfaces
        .iter()
        .map(|interface| (interface.name, interface.members))
        .chain(STANDARD.iter().copied())
    {
        push(&["  <interface name=\"", name, "\">\n"]);
        for member in members {
            match member {
                Member::Method { name, takes, gives } => {
                    push(&["    <method name=\"", name, "\">\n"]);
                    for (signature, direction) in [(takes, "in"), (gives, "out")] {
                        for argument in complete_types(signature) {
                            push(&["      <arg type=\"", argument]);
                            push(&["\" direction=\"", direction, "\"/>\n"]);
                        }
                    }
                    push(&["    </method>\n"]);
                }
                Member::Property {
                    name,
                    holds,
                    access,
                    change,
                } => {
                    push(&["    <property name=\"", name, "\" type=\"", holds]);
                    push(&["\" access=\"", access.name(), "\">\n", change.note()]);
                    push(&["    </property>\n"]);
                }
            }
        }
        push(&["  </interface>\n"]);
    }
    for child in children {
        push(&["  <node name=\"", child, "\"/>\n"]);
    }
    push(&["</node>\n"]);
    xml
}

impl Access {
    const fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::ReadWrite => "readwrite",
        }
    }
}

impl Change {
    const fn note(self) -> &'static str {
        match self {
            // What D-Bus takes for granted.
            Self::Told => "",
            #[cfg(any(feature = "media-backend", test))]
            Self::Silent => {
                "      <annotation name=\"org.freedesktop.DBus.Property.EmitsChangedSignal\" \
                 value=\"false\"/>\n"
            }
        }
    }
}

const STANDARD: [(&str, &[Member]); 3] = [
    (INTROSPECTABLE, &[method("Introspect", "", "s")]),
    (
        PEER,
        &[method("Ping", "", ""), method("GetMachineId", "", "s")],
    ),
    (
        PROPERTIES,
        &[
            method("Get", "ss", "v"),
            method("GetAll", "s", "a{sv}"),
            method("Set", "ssv", ""),
        ],
    ),
];

pub(crate) const fn method(name: &'static str, takes: &'static str, gives: &'static str) -> Member {
    Member::Method { name, takes, gives }
}

pub(crate) const fn property(name: &'static str, holds: &'static str) -> Member {
    Member::Property {
        name,
        holds,
        access: Access::Read,
        change: Change::Told,
    }
}
