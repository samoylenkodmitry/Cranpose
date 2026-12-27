use super::{ServedNode, one};
use crate::dbus::{Answer, Decoder, Dict, Interface, Refusal, method, property};

pub(super) static DOCUMENT: Interface<ServedNode> = Interface {
    name: "org.a11y.atspi.Document",
    members: &[
        property("CurrentPageNumber", "i"),
        property("PageCount", "i"),
        method("GetAttributeValue", "s", "s"),
        method("GetAttributes", "", "a{ss}"),
        method("GetLocale", "", "s"),
        method("GetTextSelections", "", "a((so)i(so)ib)"),
        method("SetTextSelections", "a((so)i(so)ib)", "b"),
    ],
    call: document,
    get: |_, _| Err(unsupported()),
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn unsupported() -> Refusal {
    Refusal::unsupported("document operation is not supported")
}

fn document(served: &ServedNode, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    let node = &served.node;
    match member {
        "GetAttributeValue" => served.reply(node.document_attribute_value(arguments.read()?)),
        "GetAttributes" => {
            let attributes = served.said(node.document_attributes())?;
            one(Dict(attributes.into_iter().collect()))
        }
        _ => Err(unsupported()),
    }
}

pub(super) static HYPERLINK: Interface<ServedNode> = Interface {
    name: "org.a11y.atspi.Hyperlink",
    members: &[
        property("NAnchors", "i"),
        property("StartIndex", "i"),
        property("EndIndex", "i"),
        method("GetObject", "i", "(so)"),
        method("GetURI", "i", "s"),
        method("IsValid", "", "b"),
    ],
    call: hyperlink,
    get: |served, property| {
        let node = &served.node;
        match property {
            "NAnchors" => served.value(node.n_anchors()),
            "StartIndex" => served.value(node.hyperlink_start_index()),
            "EndIndex" => served.value(node.hyperlink_end_index()),
            _ => Err(Refusal::unknown_property(property)),
        }
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn hyperlink(served: &ServedNode, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    let node = &served.node;
    match member {
        "GetObject" => served.found(node.hyperlink_object(arguments.read()?)),
        "GetURI" => served.reply(node.uri(arguments.read()?)),
        "IsValid" => served.reply(node.hyperlink_is_valid()),
        _ => Err(Refusal::unknown_method(member)),
    }
}
