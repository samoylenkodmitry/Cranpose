use accesskit_atspi_common::{CoordType, Rect, ScrollType};

use super::ServedNode;
use crate::dbus::{Answer, Body, Decoder, Interface, Refusal, method, property};

pub(super) type Extents = (i32, i32, i32, i32);

pub(super) const fn extents(rect: Rect) -> Extents {
    (rect.x, rect.y, rect.width, rect.height)
}

pub(super) fn pair(arguments: &mut Decoder<'_>) -> Result<(i32, i32), Refusal> {
    Ok((arguments.read()?, arguments.read()?))
}

pub(super) fn origin(arguments: &mut Decoder<'_>) -> Result<CoordType, Refusal> {
    match arguments.read::<u32>()? {
        0 => Ok(CoordType::Screen),
        1 => Ok(CoordType::Window),
        2 => Ok(CoordType::Parent),
        _ => Err(Refusal::invalid("unknown kind of coordinates")),
    }
}

pub(super) fn scroll_type(arguments: &mut Decoder<'_>) -> Result<ScrollType, Refusal> {
    Ok(match arguments.read::<u32>()? {
        0 => ScrollType::TopLeft,
        1 => ScrollType::BottomRight,
        2 => ScrollType::TopEdge,
        3 => ScrollType::BottomEdge,
        4 => ScrollType::LeftEdge,
        5 => ScrollType::RightEdge,
        6 => ScrollType::Anywhere,
        _ => return Err(Refusal::invalid("unknown kind of scroll")),
    })
}

pub(super) static COMPONENT: Interface<ServedNode> = Interface {
    name: "org.a11y.atspi.Component",
    members: &[
        method("Contains", "iiu", "b"),
        method("GetAccessibleAtPoint", "iiu", "(so)"),
        method("GetExtents", "u", "(iiii)"),
        method("GetLayer", "", "u"),
        method("GrabFocus", "", "b"),
        method("ScrollTo", "u", "b"),
        method("ScrollToPoint", "uii", "b"),
    ],
    call: component,
    get: |_, property| Err(Refusal::unknown_property(property)),
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn component(served: &ServedNode, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    let node = &served.node;
    match member {
        "Contains" => {
            let (x, y) = pair(arguments)?;
            served.reply(node.contains(x, y, origin(arguments)?))
        }
        "GetAccessibleAtPoint" => {
            let (x, y) = pair(arguments)?;
            served.found(node.accessible_at_point(x, y, origin(arguments)?))
        }
        "GetExtents" => served.reply(node.extents(origin(arguments)?).map(extents)),
        "GetLayer" => served.reply(node.layer().map(|layer| layer as u32)),
        "GrabFocus" => served.reply(node.grab_focus()),
        "ScrollTo" => served.reply(node.scroll_to(scroll_type(arguments)?)),
        "ScrollToPoint" => {
            let origin = origin(arguments)?;
            let (x, y) = pair(arguments)?;
            served.reply(node.scroll_to_point(origin, x, y))
        }
        _ => Err(Refusal::unknown_method(member)),
    }
}

pub(super) static IMAGE: Interface<ServedNode> = Interface {
    name: "org.a11y.atspi.Image",
    members: &[
        property("ImageDescription", "s"),
        property("ImageLocale", "s"),
        method("GetImageExtents", "u", "(iiii)"),
        method("GetImagePosition", "u", "ii"),
        method("GetImageSize", "", "ii"),
    ],
    call: image,
    get: |served, property| match property {
        "ImageDescription" => served.value(served.node.image_description()),
        "ImageLocale" => Err(Refusal::unsupported("image locale is not supported")),
        _ => Err(Refusal::unknown_property(property)),
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn image(served: &ServedNode, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    let node = &served.node;
    let two = |answer| served.said(answer).map(|two: (i32, i32)| Body::of(&two));
    match member {
        "GetImageExtents" => served.reply(node.image_extents(origin(arguments)?).map(extents)),
        "GetImagePosition" => two(node.image_position(origin(arguments)?)),
        "GetImageSize" => two(node.image_size()),
        _ => Err(Refusal::unknown_method(member)),
    }
}
