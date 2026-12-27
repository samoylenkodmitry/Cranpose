use accesskit_atspi_common::Granularity;

use super::{
    ServedNode, one,
    places::{extents, origin, scroll_type},
};
use crate::dbus::{Answer, Body, Decoder, Dict, Interface, Refusal, method, property};

pub(super) static TEXT: Interface<ServedNode> = Interface {
    name: "org.a11y.atspi.Text",
    members: &[
        property("CharacterCount", "i"),
        property("CaretOffset", "i"),
        method("GetStringAtOffset", "iu", "sii"),
        method("GetText", "ii", "s"),
        method("SetCaretOffset", "i", "b"),
        method("GetAttributeValue", "is", "s"),
        method("GetAttributes", "i", "a{ss}ii"),
        method("GetDefaultAttributes", "", "a{ss}"),
        method("GetCharacterExtents", "iu", "iiii"),
        method("GetOffsetAtPoint", "iiu", "i"),
        method("GetNSelections", "", "i"),
        method("GetSelection", "i", "ii"),
        method("AddSelection", "ii", "b"),
        method("RemoveSelection", "i", "b"),
        method("SetSelection", "iii", "b"),
        method("GetRangeExtents", "iiu", "iiii"),
        method("GetAttributeRun", "ib", "a{ss}ii"),
        method("ScrollSubstringTo", "iiu", "b"),
        method("ScrollSubstringToPoint", "iiuii", "b"),
    ],
    call,
    get: |served, property| match property {
        "CharacterCount" => served.value(served.node.character_count()),
        "CaretOffset" => served.value(served.node.caret_offset()),
        _ => Err(Refusal::unknown_property(property)),
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn call(served: &ServedNode, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    let node = &served.node;
    match member {
        "GetDefaultAttributes" => {
            let attributes = served.said(node.default_text_attributes())?;
            return one(Dict(attributes.into_iter().collect()));
        }
        "GetNSelections" => return served.reply(node.n_selections()),
        "GetOffsetAtPoint" => {
            let (x, y) = (arguments.read()?, arguments.read()?);
            return served.reply(node.offset_at_point(x, y, origin(arguments)?));
        }
        "GetSelection" => {
            let ends: (i32, i32) = served.said(node.selection(arguments.read()?))?;
            return Ok(Body::of(&ends));
        }
        "RemoveSelection" => return served.reply(node.remove_selection(arguments.read()?)),
        "SetSelection" => {
            let selection = arguments.read()?;
            return served.reply(node.set_selection(
                selection,
                arguments.read()?,
                arguments.read()?,
            ));
        }
        _ => {}
    }
    // The other methods name a place in the text first.
    let start: i32 = arguments.read()?;
    match member {
        "SetCaretOffset" => served.reply(node.set_caret_offset(start)),
        "GetStringAtOffset" => {
            let granularity = granularity(arguments)?;
            let string: (String, i32, i32) =
                served.said(node.string_at_offset(start, granularity))?;
            Ok(Body::of(&string))
        }
        "GetAttributeValue" => served.reply(node.text_attribute_value(start, arguments.read()?)),
        "GetAttributes" | "GetAttributeRun" => {
            let with_defaults = member == "GetAttributeRun" && arguments.read()?;
            let run = node.text_attribute_run(start, with_defaults);
            let (attributes, from, to) = served.said(run)?;
            Ok(Body::of(&(
                Dict(attributes.into_iter().collect::<Vec<_>>()),
                from,
                to,
            )))
        }
        "GetCharacterExtents" => {
            let rect = served.said(node.character_extents(start, origin(arguments)?))?;
            Ok(Body::of(&extents(rect)))
        }
        _ => call_for_range(served, member, start, arguments),
    }
}

fn call_for_range(
    served: &ServedNode,
    member: &str,
    start: i32,
    arguments: &mut Decoder<'_>,
) -> Answer {
    let node = &served.node;
    let end: i32 = arguments.read()?;
    match member {
        "GetText" => served.reply(node.text(start, end)),
        "AddSelection" => served.reply(node.add_selection(start, end)),
        "GetRangeExtents" => {
            let rect = served.said(node.range_extents(start, end, origin(arguments)?))?;
            Ok(Body::of(&extents(rect)))
        }
        "ScrollSubstringTo" => {
            served.reply(node.scroll_substring_to(start, end, scroll_type(arguments)?))
        }
        "ScrollSubstringToPoint" => {
            let origin = origin(arguments)?;
            let (x, y) = (arguments.read()?, arguments.read()?);
            served.reply(node.scroll_substring_to_point(start, end, origin, x, y))
        }
        _ => Err(Refusal::unknown_method(member)),
    }
}

fn granularity(arguments: &mut Decoder<'_>) -> Result<Granularity, Refusal> {
    Ok(match arguments.read::<u32>()? {
        0 => Granularity::Char,
        1 => Granularity::Word,
        2 => Granularity::Sentence,
        3 => Granularity::Line,
        4 => Granularity::Paragraph,
        _ => return Err(Refusal::invalid("unknown text granularity")),
    })
}

pub(super) static EDITABLE_TEXT: Interface<ServedNode> = Interface {
    name: "org.a11y.atspi.EditableText",
    members: &[
        method("SetTextContents", "s", "b"),
        method("InsertText", "isi", "b"),
        method("CopyText", "ii", ""),
        method("CutText", "ii", "b"),
        method("DeleteText", "ii", "b"),
        method("PasteText", "i", "b"),
    ],
    call: |served, member, arguments| match member {
        "SetTextContents" => served.reply(served.node.set_text_contents(arguments.read()?)),
        _ => Err(Refusal::unsupported("editing operation is not supported")),
    },
    get: |_, property| Err(Refusal::unknown_property(property)),
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};
