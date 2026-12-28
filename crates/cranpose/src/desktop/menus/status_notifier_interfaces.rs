use std::sync::Arc;

use super::{
    super::{NativeEvent, queue},
    ITEM_INTERFACE, Item, MENU_INTERFACE, MENU_PATH, ObjectPath, Picture,
    tray_menu::TrayMenu,
};
use crate::dbus::{Answer, Body, Decoder, Interface, Refusal, Variant, method, property};

pub(super) static ITEM: Interface<Item> = Interface {
    name: ITEM_INTERFACE,
    members: &[
        method("Activate", "ii", ""),
        method("SecondaryActivate", "ii", ""),
        method("ContextMenu", "ii", ""),
        method("Scroll", "is", ""),
        property("Category", "s"),
        property("Id", "s"),
        property("Title", "s"),
        property("Status", "s"),
        property("WindowId", "i"),
        property("IconThemePath", "s"),
        property("Menu", "o"),
        property("ItemIsMenu", "b"),
        property("IconName", "s"),
        property("IconPixmap", "a(iiay)"),
        property("OverlayIconName", "s"),
        property("OverlayIconPixmap", "a(iiay)"),
        property("AttentionIconName", "s"),
        property("AttentionIconPixmap", "a(iiay)"),
        property("AttentionMovieName", "s"),
        property("ToolTip", "(sa(iiay)ss)"),
    ],
    call: |item, member, _| match member {
        "Activate" if item.shown().takes_clicks => {
            queue(NativeEvent::TrayAction);
            Ok(Body::default())
        }
        "SecondaryActivate" | "Scroll" => Ok(Body::default()),
        // The panel opens the menu itself after this answer.
        _ => Err(Refusal::unknown_method(member)),
    },
    get: |item, property| {
        let shown = item.shown();
        Ok(match property {
            "Category" => Variant::new("ApplicationStatus"),
            "Id" => Variant::new(shown.id.clone()),
            "Title" => Variant::new(shown.tooltip.clone()),
            "Status" => Variant::new("Active"),
            "WindowId" => Variant::new(0_i32),
            "Menu" => Variant::new(ObjectPath::fixed(MENU_PATH)),
            "ItemIsMenu" => Variant::new(!shown.takes_clicks),
            "IconPixmap" => Variant::new(vec![shown.picture.clone()]),
            "ToolTip" => Variant::new(("", Vec::<Picture>::new(), shown.tooltip.clone(), "")),
            "IconThemePath" | "IconName" | "OverlayIconName" | "AttentionIconName"
            | "AttentionMovieName" => Variant::new(""),
            "OverlayIconPixmap" | "AttentionIconPixmap" => Variant::new(Vec::<Picture>::new()),
            _ => return Err(Refusal::unknown_property(property)),
        })
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

pub(super) static MENU: Interface<Item> = Interface {
    name: MENU_INTERFACE,
    members: &[
        method("GetLayout", "iias", "u(ia{sv}av)"),
        method("GetGroupProperties", "aias", "a(ia{sv})"),
        method("GetProperty", "is", "v"),
        method("Event", "isvu", ""),
        method("EventGroup", "a(isvu)", "ai"),
        method("AboutToShow", "i", "b"),
        method("AboutToShowGroup", "ai", "aiai"),
        property("Version", "u"),
        property("TextDirection", "s"),
        property("Status", "s"),
        property("IconThemePath", "as"),
    ],
    call: |item, member, arguments| {
        let menu = Arc::clone(&item.shown().menu);
        menu_call(&menu, member, arguments)
    },
    get: |_, property| {
        Ok(match property {
            "Version" => Variant::new(3_u32),
            "TextDirection" => Variant::new("ltr"),
            "Status" => Variant::new("normal"),
            "IconThemePath" => Variant::new(Vec::<String>::new()),
            _ => return Err(Refusal::unknown_property(property)),
        })
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn menu_call(menu: &TrayMenu, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    match member {
        "GetLayout" => layout(menu, arguments),
        "GetGroupProperties" => group_properties(menu, arguments),
        "GetProperty" => one_property(menu, arguments),
        "Event" => {
            let event = arguments.read()?;
            if take_event(menu, event) {
                Ok(Body::default())
            } else {
                Err(no_line(event.0))
            }
        }
        "EventGroup" => {
            let (events,): (Vec<MenuEvent<'_>>,) = arguments.read()?;
            let unknown = events
                .into_iter()
                .filter_map(|event| (!take_event(menu, event)).then_some(event.0));
            Ok(Body::of(&(unknown.collect::<Vec<_>>(),)))
        }
        // The menu is up to date at all times.
        "AboutToShow" => Ok(Body::of(&(false,))),
        "AboutToShowGroup" => Ok(Body::of(&(Vec::<i32>::new(), Vec::<i32>::new()))),
        _ => Err(Refusal::unknown_method(member)),
    }
}

fn no_line(id: i32) -> Refusal {
    Refusal::invalid(&format!("the menu has no item {id}"))
}

fn layout(menu: &TrayMenu, arguments: &mut Decoder<'_>) -> Answer {
    let (id, depth, names): (i32, i32, Vec<&str>) = arguments.read()?;
    let layout = menu.layout(id, depth, &names).ok_or_else(|| no_line(id))?;
    Ok(Body::of(&(menu.revision(), layout)))
}

fn group_properties(menu: &TrayMenu, arguments: &mut Decoder<'_>) -> Answer {
    let (mut ids, names): (Vec<i32>, Vec<&str>) = arguments.read()?;
    if ids.is_empty() {
        ids.extend(menu.ids());
    }
    let lines = ids
        .into_iter()
        .filter_map(|id| Some((id, menu.properties_of(id, &names)?)));
    Ok(Body::of(&(lines.collect::<Vec<_>>(),)))
}

fn one_property(menu: &TrayMenu, arguments: &mut Decoder<'_>) -> Answer {
    let (id, name): (i32, &str) = arguments.read()?;
    let properties = menu.properties_of(id, &[name]).ok_or_else(|| no_line(id))?;
    let property = properties.0.into_iter().next();
    let (_, value) = property.ok_or_else(|| Refusal::unknown_property(name))?;
    Ok(Body::of(&(value,)))
}

type MenuEvent<'a> = (i32, &'a str, crate::dbus::decode::Received<'a>, u32);

// Says whether the menu has the item of the event.
fn take_event(menu: &TrayMenu, (id, event, _, _): MenuEvent<'_>) -> bool {
    if event == "clicked"
        && let Some(path) = menu.clicked(id)
    {
        queue(NativeEvent::Menu(path.to_owned()));
    }
    menu.holds(id)
}
