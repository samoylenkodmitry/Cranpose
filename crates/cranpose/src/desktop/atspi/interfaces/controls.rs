use super::{ServedNode, child_index, one};
use crate::dbus::{Access, Answer, Change, Decoder, Interface, Member, Refusal, method, property};

pub(super) static ACTION: Interface<ServedNode> = Interface {
    name: "org.a11y.atspi.Action",
    members: &[
        property("NActions", "i"),
        method("GetDescription", "i", "s"),
        method("GetName", "i", "s"),
        method("GetLocalizedName", "i", "s"),
        method("GetKeyBinding", "i", "s"),
        method("GetActions", "", "a(sss)"),
        method("DoAction", "i", "b"),
    ],
    call: act,
    get: |served, property| match property {
        "NActions" => served.value(served.node.n_actions()),
        _ => Err(Refusal::unknown_property(property)),
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn act(served: &ServedNode, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    let node = &served.node;
    match member {
        "GetDescription" | "GetKeyBinding" => one(""),
        "GetName" | "GetLocalizedName" => served.reply(node.action_name(arguments.read()?)),
        "GetActions" => {
            let actions = served.said(node.actions())?.into_iter();
            let texts = |action: accesskit_atspi_common::Action| {
                (
                    action.localized_name,
                    action.description,
                    action.key_binding,
                )
            };
            one(actions.map(texts).collect::<Vec<_>>())
        }
        "DoAction" => served.reply(node.do_action(arguments.read()?)),
        _ => Err(Refusal::unknown_method(member)),
    }
}

pub(super) static SELECTION: Interface<ServedNode> = Interface {
    name: "org.a11y.atspi.Selection",
    members: &[
        property("NSelectedChildren", "i"),
        method("GetSelectedChild", "i", "(so)"),
        method("SelectChild", "i", "b"),
        method("DeselectSelectedChild", "i", "b"),
        method("IsChildSelected", "i", "b"),
        method("SelectAll", "", "b"),
        method("ClearSelection", "", "b"),
        method("DeselectChild", "i", "b"),
    ],
    call: select,
    get: |served, property| match property {
        "NSelectedChildren" => served.value(served.node.n_selected_children()),
        _ => Err(Refusal::unknown_property(property)),
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn select(served: &ServedNode, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    let node = &served.node;
    match member {
        "SelectAll" => return served.reply(node.select_all()),
        "ClearSelection" => return served.reply(node.clear_selection()),
        _ => {}
    }
    let index = child_index(arguments)?;
    match member {
        "GetSelectedChild" => served.found(node.selected_child(index)),
        "SelectChild" => served.reply(node.select_child(index)),
        "DeselectSelectedChild" => served.reply(node.deselect_selected_child(index)),
        "IsChildSelected" => served.reply(node.is_child_selected(index)),
        "DeselectChild" => served.reply(node.deselect_child(index)),
        _ => Err(Refusal::unknown_method(member)),
    }
}

pub(super) static VALUE: Interface<ServedNode> = Interface {
    name: "org.a11y.atspi.Value",
    members: &[
        property("MinimumValue", "d"),
        property("MaximumValue", "d"),
        property("MinimumIncrement", "d"),
        Member::Property {
            name: "CurrentValue",
            holds: "d",
            access: Access::ReadWrite,
            change: Change::Told,
        },
    ],
    call: |_, member, _| Err(Refusal::unknown_method(member)),
    get: |served, property| {
        let node = &served.node;
        match property {
            "MinimumValue" => served.value(node.minimum_value()),
            "MaximumValue" => served.value(node.maximum_value()),
            "MinimumIncrement" => served.value(node.minimum_increment()),
            "CurrentValue" => served.value(node.current_value()),
            _ => Err(Refusal::unknown_property(property)),
        }
    },
    set: |served, _, value| {
        let value = value
            .get()
            .ok_or_else(|| Refusal::invalid("the value is a double"))?;
        served.said(served.node.set_current_value(value))
    },
};
