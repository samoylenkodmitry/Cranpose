use accesskit_atspi_common::{
    Error, FullNodeId, InterfaceSet, NodeIdOrRoot, PlatformNode, StateSet,
};
use atspi_common::Interface as Kind;

use super::object_id::{ObjectId, Reference, no_object};
use crate::dbus::{Answer, Body, Decoder, Encode, Interface, Refusal, Variant};

mod accessible;
mod controls;
mod documents;
mod places;
mod text;

pub(super) use accessible::MEMBERS_OF_ROOT;

pub(super) const ACCESSIBLE_NAME: &str = "org.a11y.atspi.Accessible";

pub(super) struct ServedNode {
    node: PlatformNode,
    bus_name: String,
}

impl ServedNode {
    pub(super) fn new(node: PlatformNode, bus_name: &str) -> Self {
        Self {
            node,
            bus_name: bus_name.to_owned(),
        }
    }

    fn sibling(&self, node: FullNodeId) -> Reference {
        ObjectId::Node {
            window: self.node.adapter_id(),
            node,
        }
        .at(&self.bus_name)
    }

    // What the node says, or why it does not.
    fn said<T>(&self, answer: Result<T, Error>) -> Result<T, Refusal> {
        answer.map_err(|error| {
            let node = NodeIdOrRoot::Node(self.node.id());
            refusal(ObjectId::in_window(self.node.adapter_id(), node), error)
        })
    }

    fn found(&self, answer: Result<Option<FullNodeId>, Error>) -> Answer {
        one(self
            .said(answer)?
            .map_or_else(no_object, |node| self.sibling(node)))
    }

    fn value<T>(&self, answer: Result<T, Error>) -> Result<Variant, Refusal>
    where
        T: Encode + Send + 'static,
    {
        self.said(answer).map(Variant::new)
    }

    fn reply<T: Encode>(&self, answer: Result<T, Error>) -> Answer {
        one(self.said(answer)?)
    }
}

pub(super) fn refusal(object: ObjectId, error: Error) -> Refusal {
    match error {
        Error::Defunct | Error::UnsupportedInterface => Refusal::unknown_object(&object.path().0),
        Error::TooManyChildren => Refusal::failed("Too many children."),
        Error::IndexOutOfRange => Refusal::failed("Index is too big."),
        Error::TooManyCharacters => Refusal::failed("Too many characters."),
        Error::UnsupportedTextGranularity => Refusal::failed("Unsupported text granularity."),
    }
}

pub(super) fn one(value: impl Encode) -> Answer {
    Ok(Body::of(&(value,)))
}

pub(super) fn child_index(arguments: &mut Decoder<'_>) -> Result<usize, Refusal> {
    usize::try_from(arguments.read::<i32>()?)
        .map_err(|_| Refusal::invalid("Index can't be negative."))
}

pub(super) fn state_words(states: StateSet) -> Vec<u32> {
    let [low @ .., a, b, c, d] = states.bits().to_le_bytes();
    vec![u32::from_le_bytes(low), u32::from_le_bytes([a, b, c, d])]
}

static ALL: [(Kind, &Interface<ServedNode>); 10] = [
    (Kind::Accessible, &accessible::ACCESSIBLE),
    (Kind::Action, &controls::ACTION),
    (Kind::Component, &places::COMPONENT),
    (Kind::Document, &documents::DOCUMENT),
    (Kind::EditableText, &text::EDITABLE_TEXT),
    (Kind::Hyperlink, &documents::HYPERLINK),
    (Kind::Image, &places::IMAGE),
    (Kind::Selection, &controls::SELECTION),
    (Kind::Text, &text::TEXT),
    (Kind::Value, &controls::VALUE),
];

fn in_set(set: InterfaceSet) -> impl Iterator<Item = &'static Interface<ServedNode>> {
    ALL.iter()
        .filter(move |(kind, _)| set.contains(*kind))
        .map(|(_, interface)| *interface)
}

pub(super) fn names(set: InterfaceSet) -> Vec<&'static str> {
    in_set(set).map(|interface| interface.name).collect()
}

// The interfaces that the node serves now. A node that is gone has only the
// one whose answers say so.
pub(super) fn of(node: &ServedNode) -> Vec<&'static Interface<ServedNode>> {
    let gone = |_| InterfaceSet::new(Kind::Accessible);
    in_set(node.node.interfaces().unwrap_or_else(gone)).collect()
}
