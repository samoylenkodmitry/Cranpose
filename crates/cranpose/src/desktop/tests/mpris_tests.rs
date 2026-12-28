use cranpose_services::{
    HostController, MediaCommand, PlatformDirectories, clear_application_id, clear_host_controller,
    observe_media_commands, set_application_id, set_host_controller,
};

use super::*;
use crate::dbus::{Destination, decode::Received};

#[test]
fn an_app_name_becomes_one_bus_name_element() {
    assert_eq!(
        bus_name("io.cranamp.app"),
        "org.mpris.MediaPlayer2.io_cranamp_app"
    );
    assert_eq!(bus_name("7zip"), "org.mpris.MediaPlayer2._7zip");
    assert_eq!(bus_name(""), "org.mpris.MediaPlayer2._");
}

#[test]
fn a_stopped_or_closed_item_reads_as_stopped() {
    assert_eq!(status_name(Some(Status::Playing)), "Playing");
    assert_eq!(status_name(Some(Status::Paused)), "Paused");
    assert_eq!(status_name(None), "Stopped");
}

// Runs under `just session-bus`, which provides a disposable session bus.
#[test]
#[ignore = "requires a session bus"]
fn a_client_reads_the_playing_item_and_its_commands_reach_the_app() {
    let scratch = crate::test_scratch_dir("mpris");
    set_host_controller(Arc::new(ScratchHost(scratch.clone())));
    set_application_id("cranpose-mpris-test").expect("application id");
    let name = bus_name("cranpose-mpris-test");
    let mut controls = Controls::connect(&name, "MPRIS test".to_owned()).expect("the session bus");
    let mut metadata = MediaMetadata::titled("Bus Song");
    metadata.artist = "Artist".to_owned();
    metadata.duration = Some(Duration::from_secs(90));
    metadata.artwork = Some(MediaArtwork::new(vec![1, 2, 3], "image/png"));
    controls.show(Some(&NowPlaying {
        metadata,
        status: Status::Playing,
        position: Duration::ZERO,
    }));

    let mut client = Connection::open(&BusAddress::session()).expect("a client connection");
    let mut read = |property: &str| {
        let properties = Destination {
            name: &name,
            path: PATH,
            interface: "org.freedesktop.DBus.Properties",
        };
        client
            .call(properties, "Get", &(PLAYER, property))
            .expect(property)
    };
    let text = |reply: &Message| {
        let (value,): (Received<'_>,) = reply.read().expect("a variant");
        value.get::<String>().expect("a text")
    };

    assert_eq!(text(&read("PlaybackStatus")), "Playing");
    let reply = read("Metadata");
    let (metadata,): (Received<'_>,) = reply.read().expect("a variant");
    let Dict(metadata) = metadata
        .get::<Dict<&str, Received<'_>>>()
        .expect("a dictionary");
    let value = |key: &str| {
        let found = metadata.iter().find(|(name, _)| *name == key);
        found.expect(key).1
    };
    assert_eq!(value("xesam:title").get(), Some("Bus Song"));
    assert_eq!(value("mpris:length").get(), Some(90_000_000_i64));
    let cover: String = value("mpris:artUrl").get().expect("the cover");
    assert!(cover.starts_with("file://"), "{cover}");

    let heard = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&heard);
    let _observer = observe_media_commands(move |command| lock_commands(&sink).push(command));
    let player = Destination {
        name: &name,
        path: PATH,
        interface: PLAYER,
    };
    let mut caller = Connection::open(&BusAddress::session()).expect("a client connection");
    caller.call(player, "Next", &()).expect("Next");
    assert_eq!(*lock_commands(&heard), [MediaCommand::Next]);

    controls.show(None);
    assert_eq!(text(&read("PlaybackStatus")), "Stopped");
    let path = cover.trim_start_matches("file://");
    assert!(
        !Path::new(path).exists(),
        "the cover file outlived the item"
    );
    clear_application_id();
    clear_host_controller();
    std::fs::remove_dir_all(scratch).expect("remove the scratch folder");
}

// The app's folders, all in the test's scratch folder.
struct ScratchHost(PathBuf);

impl HostController for ScratchHost {
    fn set_keep_screen_on(&self, _enabled: bool) {}
    fn platform_directories(&self) -> Option<PlatformDirectories> {
        Some(PlatformDirectories {
            data: self.0.join("data"),
            config: self.0.join("config"),
            cache: self.0.join("cache"),
            documents: None,
            temporary: self.0.join("temporary"),
            shared: None,
        })
    }
    fn exit(&self) {}
    fn background(&self) {}
}

fn lock_commands(commands: &Mutex<Vec<MediaCommand>>) -> MutexGuard<'_, Vec<MediaCommand>> {
    commands.lock().unwrap_or_else(PoisonError::into_inner)
}
