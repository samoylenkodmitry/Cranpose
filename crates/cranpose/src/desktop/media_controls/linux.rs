use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use cranpose_services::{MediaArtwork, MediaMetadata, uri_for_path};
use winit::window::Window;

use super::{NowPlaying, Status};
use crate::dbus::{
    Body, BusAddress, BusError, Connection, Dict, Kind, Message, ObjectPath, Sender, Variant,
    answer, answer_above,
};

#[path = "mpris_interfaces.rs"]
mod interfaces;

// A client asks an MPRIS player for the position when it wants it.
pub(super) const POSITION_REFRESH: Option<Duration> = None;

const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";

type Metadata = Dict<&'static str, Variant>;

// The open item, which the thread of the bus shows to the clients.
#[derive(Default)]
struct Shown(Option<Item>);

struct Item {
    track: u64,
    status: Status,
    metadata: MediaMetadata,
    cover: Option<PathBuf>,
}

impl Shown {
    fn status(&self) -> Option<Status> {
        self.0.as_ref().map(|item| item.status)
    }

    fn track(&self) -> Option<ObjectPath> {
        self.0.as_ref().map(Item::path)
    }

    fn seekable(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|item| item.metadata.duration.is_some())
    }

    fn metadata(&self) -> Metadata {
        self.0
            .as_ref()
            .map_or_else(|| Dict(Vec::new()), Item::values)
    }
}

impl Item {
    fn path(&self) -> ObjectPath {
        ObjectPath(format!("/org/cranpose/track/{}", self.track).into())
    }

    fn values(&self) -> Metadata {
        let metadata = &self.metadata;
        let mut values = vec![
            ("mpris:trackid", Variant::new(self.path())),
            ("xesam:title", Variant::new(metadata.title.clone())),
            ("xesam:album", Variant::new(metadata.album.clone())),
        ];
        if !metadata.artist.is_empty() {
            values.push(("xesam:artist", Variant::new(vec![metadata.artist.clone()])));
        }
        if let Some(duration) = metadata.duration {
            values.push(("mpris:length", Variant::new(micros(duration))));
        }
        if let Some(cover) = &self.cover {
            values.push(("mpris:artUrl", Variant::new(uri_for_path(cover))));
        }
        Dict(values)
    }
}

struct Player {
    identity: String,
    shown: Arc<Mutex<Shown>>,
}

impl Player {
    fn shown(&self) -> MutexGuard<'_, Shown> {
        lock(&self.shown)
    }
}

pub(super) struct Controls {
    bus: Sender,
    shown: Arc<Mutex<Shown>>,
    tracks: u64,
    item: Option<MediaMetadata>,
    cover: Option<PathBuf>,
}

impl Controls {
    pub(super) fn new(window: &dyn Window) -> Option<Self> {
        let identity = window.title();
        let element = cranpose_services::application_id().unwrap_or_else(|| identity.clone());
        Self::connect(&bus_name(&element), identity)
            .map_err(|error| log::warn!("MPRIS is unavailable: {error}"))
            .ok()
    }

    fn connect(name: &str, identity: String) -> Result<Self, BusError> {
        let mut connection = Connection::open(&BusAddress::session())?;
        // A second instance of the app takes a name of its own, as MPRIS asks.
        if !connection.request_name(name)? {
            connection.request_name(&format!("{name}.instance{}", std::process::id()))?;
        }
        let bus = connection.sender();
        let shown = Arc::<Mutex<Shown>>::default();
        let player = Player {
            identity,
            shown: Arc::clone(&shown),
        };
        std::thread::Builder::new()
            .name("cranpose-mpris".into())
            .spawn(move || serve(connection, &player))?;
        Ok(Self {
            bus,
            shown,
            tracks: 0,
            item: None,
            cover: None,
        })
    }

    pub(super) fn show(&mut self, now: Option<&NowPlaying>) {
        let item = now.map(|now| &now.metadata);
        if self.item.as_ref() != item {
            self.item = item.cloned();
            self.tracks += 1;
            self.show_cover(now.and_then(|now| now.metadata.artwork.as_ref()));
        }
        let changed = {
            let mut shown = lock(&self.shown);
            shown.0 = now.map(|now| Item {
                track: self.tracks,
                status: now.status,
                metadata: now.metadata.clone(),
                cover: self.cover.clone(),
            });
            Dict(vec![
                ("PlaybackStatus", Variant::new(status_name(shown.status()))),
                ("Metadata", Variant::new(shown.metadata())),
                ("CanPlay", Variant::new(now.is_some())),
                ("CanPause", Variant::new(now.is_some())),
                ("CanSeek", Variant::new(shown.seekable())),
            ])
        };
        let body = Body::of(&(PLAYER, changed, Vec::<&str>::new()));
        let interface = "org.freedesktop.DBus.Properties";
        let signal = Message::signal(PATH, interface, "PropertiesChanged", body);
        if let Err(error) = self.bus.send(&signal) {
            log::warn!("MPRIS could not announce the playing item: {error}");
        }
    }

    pub(super) fn show_position(&mut self, now: &NowPlaying) {
        let position = Body::of(&(micros(now.position),));
        if let Err(error) = self
            .bus
            .send(&Message::signal(PATH, PLAYER, "Seeked", position))
        {
            log::warn!("MPRIS could not announce a seek: {error}");
        }
    }

    // MPRIS takes the cover as a URL, so it is written to a file of its own.
    fn show_cover(&mut self, artwork: Option<&MediaArtwork>) {
        if let Some(old) = self.cover.take() {
            remove_cover(&old);
        }
        self.cover = artwork.and_then(|artwork| {
            write_cover(artwork)
                .map_err(|error| log::warn!("MPRIS could not store the cover: {error}"))
                .ok()
        });
    }
}

impl Drop for Controls {
    fn drop(&mut self) {
        self.bus.close();
        if let Some(cover) = self.cover.take() {
            remove_cover(&cover);
        }
    }
}

// Answers the clients until the connection ends.
fn serve(mut connection: Connection, player: &Player) {
    let bus = connection.sender();
    while let Ok(call) = connection.next() {
        if call.kind != Kind::Call {
            continue;
        }
        let reply = match call.path.as_deref() {
            Some(PATH) => answer(&call, player, &[&interfaces::ROOT, &interfaces::CONTROLS]),
            _ => answer_above(&call, [PATH]),
        };
        if call.wants_reply && bus.send(&reply).is_err() {
            return;
        }
    }
}

// `org.mpris.MediaPlayer2.` and the app's name as one bus name element.
pub(super) fn bus_name(app: &str) -> String {
    let mut element: String = app
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if element.is_empty() || element.starts_with(|c: char| c.is_ascii_digit()) {
        element.insert(0, '_');
    }
    format!("org.mpris.MediaPlayer2.{element}")
}

// A cover that the cache lost already needs no removal.
fn remove_cover(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("the old media cover stays at {}: {error}", path.display());
    }
}

fn write_cover(artwork: &MediaArtwork) -> std::io::Result<PathBuf> {
    let directory = cranpose_services::application_directories()
        .map_err(|error| std::io::Error::other(error.to_string()))?
        .cache
        .join("media-artwork");
    std::fs::create_dir_all(&directory)?;
    let extension = match artwork.mime.as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "img",
    };
    let mut hasher = DefaultHasher::new();
    artwork.bytes.hash(&mut hasher);
    let path = directory.join(format!("cover-{:016x}.{extension}", hasher.finish()));
    std::fs::write(&path, &artwork.bytes)?;
    Ok(path)
}

fn micros(duration: Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or(i64::MAX)
}

pub(super) fn status_name(status: Option<Status>) -> &'static str {
    match status {
        Some(Status::Playing) => "Playing",
        Some(Status::Paused) => "Paused",
        Some(Status::Stopped) | None => "Stopped",
    }
}

fn lock(shown: &Mutex<Shown>) -> MutexGuard<'_, Shown> {
    shown.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "../tests/mpris_tests.rs"]
mod tests;
