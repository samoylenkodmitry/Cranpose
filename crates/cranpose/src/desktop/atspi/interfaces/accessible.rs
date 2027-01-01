use super::{ACCESSIBLE_NAME, ServedNode, child_index, names, one, state_words};
use crate::{
    dbus::{Answer, Decoder, Dict, Interface, Member, Refusal, Variant, method, property},
    desktop::atspi::object_id::{ObjectId, Reference},
};

// The app itself has all of these but the last two.
static MEMBERS: [Member; 16] = [
    property("Name", "s"),
    property("Description", "s"),
    property("Parent", "(so)"),
    property("ChildCount", "i"),
    property("Locale", "s"),
    property("AccessibleId", "s"),
    method("GetChildAtIndex", "i", "(so)"),
    method("GetChildren", "", "a(so)"),
    method("GetIndexInParent", "", "i"),
    method("GetRelationSet", "", "a(ua(so))"),
    method("GetRole", "", "u"),
    method("GetState", "", "au"),
    method("GetApplication", "", "(so)"),
    method("GetInterfaces", "", "as"),
    method("GetLocalizedRoleName", "", "s"),
    method("GetAttributes", "", "a{ss}"),
];
pub(in crate::desktop::atspi) static MEMBERS_OF_ROOT: &[Member] = MEMBERS.split_at(14).0;

pub(super) static ACCESSIBLE: Interface<ServedNode> = Interface {
    name: ACCESSIBLE_NAME,
    members: &MEMBERS,
    call,
    get: |served, property| {
        let node = &served.node;
        match property {
            "Name" => served.value(node.name()),
            "Description" => served.value(node.description()),
            "Parent" => {
                let parent = served.said(node.parent())?;
                let parent = ObjectId::in_window(node.adapter_id(), parent);
                Ok(Variant::new(parent.at(&served.bus_name)))
            }
            "ChildCount" => served.value(node.child_count()),
            "Locale" => Ok(Variant::new("")),
            "AccessibleId" => served.value(node.accessible_id()),
            _ => Err(Refusal::unknown_property(property)),
        }
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn call(served: &ServedNode, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    let node = &served.node;
    let sibling = |node| served.sibling(node);
    match member {
        "GetChildAtIndex" => served.found(node.child_at_index(child_index(arguments)?)),
        "GetChildren" => served.reply(node.map_children::<Vec<Reference>, _>(sibling)),
        "GetIndexInParent" => served.reply(node.index_in_parent()),
        "GetRelationSet" => {
            let relations = served.said(node.relation_set(sibling))?;
            let relations = relations.into_iter();
            let numbered = relations.map(|(relation, nodes)| (relation as u32, nodes));
            one(numbered.collect::<Vec<_>>())
        }
        "GetRole" => served.reply(node.role().map(|role| role as u32)),
        "GetLocalizedRoleName" => served.reply(node.localized_role_name()),
        "GetState" => one(state_words(node.state())),
        "GetAttributes" => {
            let attributes = served.said(node.attributes())?;
            one(Dict(attributes.into_iter().collect()))
        }
        "GetApplication" => one(ObjectId::Root.at(&served.bus_name)),
        "GetInterfaces" => served.reply(node.interfaces().map(names)),
        _ => Err(Refusal::unknown_method(member)),
    }
}
