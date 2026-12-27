use accesskit_atspi_common::{CacheNode, Error, NodeIdOrRoot};

use super::{
    interfaces::{ACCESSIBLE_NAME, child_index, names, one, refusal, state_words},
    object_id::{ObjectId, Reference, no_object},
    objects::Objects,
};
use crate::dbus::{
    Access, Answer, Change, Decoder, Interface, Member, Refusal, Variant, method, property,
};

pub(super) const CACHE_NAME: &str = "org.a11y.atspi.Cache";

const APPLICATION_NAME: &str = "org.a11y.atspi.Application";
const ROOT_NAMES: [&str; 2] = [ACCESSIBLE_NAME, APPLICATION_NAME];

pub(super) static APPLICATION: Interface<Objects> = Interface {
    name: APPLICATION_NAME,
    members: &[
        property("ToolkitName", "s"),
        property("Version", "s"),
        property("AtspiVersion", "s"),
        Member::Property {
            name: "Id",
            holds: "i",
            access: Access::ReadWrite,
            change: Change::Told,
        },
    ],
    call: |_, member, _| Err(Refusal::unknown_method(member)),
    get: |app, property| {
        Ok(match property {
            "ToolkitName" => Variant::new(app.root.toolkit_name().map_err(root_refusal)?),
            "Version" => Variant::new(app.root.toolkit_version().map_err(root_refusal)?),
            "AtspiVersion" => Variant::new("2.1"),
            "Id" => Variant::new(app.root.id().map_err(root_refusal)?),
            _ => return Err(Refusal::unknown_property(property)),
        })
    },
    // The desktop numbers its apps.
    set: |app, _, value| {
        let wrong_type = || Refusal::invalid("the value has another type");
        let id = value.get().ok_or_else(wrong_type)?;
        app.root.clone().set_id(id).map_err(root_refusal)
    },
};

pub(super) static ROOT_ACCESSIBLE: Interface<Objects> = Interface {
    name: ACCESSIBLE_NAME,
    members: &[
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
    ],
    call: root_accessible,
    get: |app, property| {
        let root = &app.root;
        Ok(match property {
            "Name" => Variant::new(root.name().map_err(root_refusal)?),
            "Description" => Variant::new(root.description().map_err(root_refusal)?),
            "Parent" => Variant::new(app.desktop.clone()),
            "ChildCount" => Variant::new(root.child_count().map_err(root_refusal)?),
            "Locale" | "AccessibleId" => Variant::new(""),
            _ => return Err(Refusal::unknown_property(property)),
        })
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn root_accessible(app: &Objects, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    let root = &app.root;
    let reference = |(window, node)| ObjectId::Node { window, node }.at(&app.bus_name);
    match member {
        "GetChildAtIndex" => {
            let child = root
                .child_id_at_index(child_index(arguments)?)
                .map_err(root_refusal)?;
            one(child.map_or_else(no_object, reference))
        }
        "GetChildren" => {
            let children: Vec<Reference> = root.map_child_ids(reference).map_err(root_refusal)?;
            one(children)
        }
        "GetIndexInParent" => one(root.index_in_parent()),
        "GetRelationSet" => one(Vec::<(u32, Vec<Reference>)>::new()),
        "GetRole" => one(root.role() as u32),
        "GetState" => one(state_words(root.state())),
        "GetApplication" => one(ObjectId::Root.at(&app.bus_name)),
        "GetInterfaces" => one(ROOT_NAMES.to_vec()),
        _ => Err(Refusal::unknown_method(member)),
    }
}

// What a client keeps of an object: the object, its app and its parent, its
// index and its count of children, its interfaces, name, role, description
// and states.
pub(super) type CacheItem = (
    Reference,
    Reference,
    Reference,
    i32,
    i32,
    Vec<&'static str>,
    String,
    u32,
    String,
    Vec<u32>,
);

pub(super) static CACHE_ITEMS: Interface<Objects> = Interface {
    name: CACHE_NAME,
    members: &[method("GetItems", "", "a((so)(so)(so)iiassusau)")],
    call: |app, _, _| one(cache_items(app).map_err(root_refusal)?),
    get: |_, property| Err(Refusal::unknown_property(property)),
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn cache_items(app: &Objects) -> Result<Vec<CacheItem>, Error> {
    let root = &app.root;
    let mut items = vec![(
        ObjectId::Root.at(&app.bus_name),
        ObjectId::Root.at(&app.bus_name),
        app.desktop.clone(),
        root.index_in_parent(),
        root.child_count()?,
        ROOT_NAMES.to_vec(),
        root.name()?,
        root.role() as u32,
        root.description()?,
        state_words(root.state()),
    )];
    let nodes: Vec<CacheItem> =
        root.map_descendant_cache_nodes(|node| cache_item(&app.bus_name, node))?;
    items.extend(nodes);
    Ok(items)
}

pub(super) fn cache_item(bus_name: &str, node: CacheNode) -> CacheItem {
    let at = |id| ObjectId::in_window(node.adapter_id, id).at(bus_name);
    (
        at(NodeIdOrRoot::Node(node.id)),
        at(NodeIdOrRoot::Root),
        at(node.parent),
        node.index_in_parent,
        node.child_count,
        names(node.interfaces),
        node.name,
        node.role as u32,
        node.description,
        state_words(node.states),
    )
}

fn root_refusal(error: Error) -> Refusal {
    refusal(ObjectId::Root, error)
}
