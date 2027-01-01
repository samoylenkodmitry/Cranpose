use std::time::Duration;

use cranpose_services::{MediaCommand, playback_progress, publish_media_command};

use super::{PLAYER, Player, micros, status_name};
use crate::dbus::{
    Access, Answer, Body, Change, Decoder, Interface, Member, ObjectPath, Refusal, Variant, method,
    property,
};

pub(super) static ROOT: Interface<Player> = Interface {
    name: "org.mpris.MediaPlayer2",
    members: &[
        method("Raise", "", ""),
        method("Quit", "", ""),
        property("CanQuit", "b"),
        property("CanRaise", "b"),
        property("HasTrackList", "b"),
        property("Identity", "s"),
        property("SupportedUriSchemes", "as"),
        property("SupportedMimeTypes", "as"),
    ],
    // Neither the window nor the app is the client's to raise or to end.
    call: |_, _, _| Ok(Body::default()),
    get: |player, property| {
        Ok(match property {
            "CanQuit" | "CanRaise" | "HasTrackList" => Variant::new(false),
            "Identity" => Variant::new(player.identity.clone()),
            "SupportedUriSchemes" | "SupportedMimeTypes" => Variant::new(Vec::<String>::new()),
            _ => return Err(Refusal::unknown_property(property)),
        })
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

pub(super) static CONTROLS: Interface<Player> = Interface {
    name: PLAYER,
    members: &[
        method("Next", "", ""),
        method("Previous", "", ""),
        method("Pause", "", ""),
        method("PlayPause", "", ""),
        method("Stop", "", ""),
        method("Play", "", ""),
        method("Seek", "x", ""),
        method("SetPosition", "ox", ""),
        method("OpenUri", "s", ""),
        property("PlaybackStatus", "s"),
        property("Rate", "d"),
        property("MinimumRate", "d"),
        property("MaximumRate", "d"),
        property("Metadata", "a{sv}"),
        property("Volume", "d"),
        Member::Property {
            name: "Position",
            holds: "x",
            access: Access::Read,
            change: Change::Silent,
        },
        property("CanGoNext", "b"),
        property("CanGoPrevious", "b"),
        property("CanPlay", "b"),
        property("CanPause", "b"),
        property("CanSeek", "b"),
        property("CanControl", "b"),
    ],
    call: control,
    get: |player, property| {
        let shown = player.shown();
        Ok(match property {
            "PlaybackStatus" => Variant::new(status_name(shown.status())),
            "Rate" | "MinimumRate" | "MaximumRate" | "Volume" => Variant::new(1.0),
            "Metadata" => Variant::new(shown.metadata()),
            "Position" => Variant::new(micros(playback_progress().position)),
            "CanGoNext" | "CanGoPrevious" | "CanControl" => Variant::new(true),
            "CanPlay" | "CanPause" => Variant::new(shown.status().is_some()),
            "CanSeek" => Variant::new(shown.seekable()),
            _ => return Err(Refusal::unknown_property(property)),
        })
    },
    set: |_, property, _| Err(Refusal::unknown_property(property)),
};

fn control(player: &Player, member: &str, arguments: &mut Decoder<'_>) -> Answer {
    let command = match member {
        "Next" => MediaCommand::Next,
        "Previous" => MediaCommand::Previous,
        "Pause" => MediaCommand::Pause,
        "PlayPause" => MediaCommand::TogglePlayPause,
        "Stop" => MediaCommand::Stop,
        "Play" => MediaCommand::Play,
        "Seek" => {
            let offset: i64 = arguments.read()?;
            let position = playback_progress().position;
            let distance = Duration::from_micros(offset.unsigned_abs());
            MediaCommand::SeekTo(if offset < 0 {
                position.saturating_sub(distance)
            } else {
                position.saturating_add(distance)
            })
        }
        "SetPosition" => {
            let (track, position): (ObjectPath, i64) = arguments.read()?;
            // A client that names an item closed since then means another one.
            if position < 0 || player.shown().track().as_ref() != Some(&track) {
                return Ok(Body::default());
            }
            MediaCommand::SeekTo(Duration::from_micros(position.unsigned_abs()))
        }
        _ => return Ok(Body::default()),
    };
    publish_media_command(command);
    Ok(Body::default())
}
