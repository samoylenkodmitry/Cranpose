//! The whole players: a finger, the keys and a screen reader drive them.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use cranpose::{
    KeyEvent, MediaByteSource, MediaItem, MediaProperties, Player, PlayerBackendFactory,
    PlayerError, PlayerEvent, PlayerObserver, PlayerSink, PlayerState, RepeatMode,
    prelude::{
        AudioPlayerBar, AudioPlayerSpec, Key, MediaPlayback, Modifier, PlayMedia, PlayMediaAt,
        Text, TextStyle, VideoPlayer, VideoPlayerSpec,
    },
    rememberPlayerWith,
};
use cranpose_testing::{
    PlacedSemanticsNode, RobotTestRule, TestRenderer, create_headless_robot_test,
    placed_semantics_from_shell,
};

use crate::{host_effects::system_bars, player_test_support::TestFactory};

type Robot = RobotTestRule<TestRenderer>;

const FRAME: u64 = 16_666_667;

// A player with a film of 100 seconds, whose first 40 seconds are here.
struct Film {
    player: Player,
    sink: PlayerSink,
    seeks: Arc<Mutex<Vec<Duration>>>,
    _observer: PlayerObserver,
}

fn film() -> Film {
    let factory = TestFactory::new();
    let player = Player::builder()
        .with_backend_factory(Arc::clone(&factory) as Arc<dyn PlayerBackendFactory>)
        .build()
        .expect("a player");
    let seeks: Arc<Mutex<Vec<Duration>>> = Arc::default();
    let log = Arc::clone(&seeks);
    let observer = player.observe_events(move |event| {
        if let PlayerEvent::PositionDiscontinuity { position, .. } = event {
            log.lock().expect("the seeks").push(position);
        }
    });
    let sink = factory.sink();
    Film {
        player,
        sink,
        seeks,
        _observer: observer,
    }
}

impl Film {
    fn arrive(&self) {
        self.sink.set_media_properties(MediaProperties {
            duration: Some(Duration::from_secs(100)),
            is_live: false,
            is_seekable: true,
        });
        self.sink
            .set_progress(Duration::from_secs(20), Duration::from_secs(40));
        self.sink.set_playback_state(PlayerState::Ready);
        self.seeks.lock().expect("the seeks").clear();
    }

    fn seeks(&self) -> Vec<Duration> {
        self.seeks.lock().expect("the seeks").clone()
    }
}

fn screen(content: impl FnMut() + 'static) -> Robot {
    let mut robot = create_headless_robot_test(400, 700, content);
    robot.shell_mut().set_semantics_enabled(true);
    pass(&mut robot, 30);
    robot
}

fn pass(robot: &mut Robot, frames: u32) {
    for _ in 0..frames {
        robot.advance_time(FRAME);
    }
}

fn find(robot: &mut Robot, label: &str) -> Option<PlacedSemanticsNode> {
    let tree = placed_semantics_from_shell(robot.shell_mut())?;
    let mut nodes = tree.flatten().into_iter();
    nodes
        .find(|node| node.label.as_deref() == Some(label))
        .cloned()
}

fn tap(robot: &mut Robot, label: &str) {
    let bounds = find(robot, label)
        .unwrap_or_else(|| panic!("nothing is named {label}"))
        .target_bounds();
    let (x, y) = (
        bounds.x + bounds.width * 0.5,
        bounds.y + bounds.height * 0.5,
    );
    robot.mouse_move(x, y);
    robot.mouse_down();
    robot.mouse_up();
    pass(robot, 30);
}

fn video(film: &Film) -> Robot {
    video_with_preview(film, false)
}

fn video_with_preview(film: &Film, preview: bool) -> Robot {
    let player = film.player.clone();
    screen(move || {
        PlayMedia(
            player.clone(),
            MediaItem::new("https://example.com/film.mp4"),
            MediaPlayback::Once,
        );
        VideoPlayer(
            player.clone(),
            Modifier::empty().fill_max_size(),
            VideoPlayerSpec {
                stated_duration: Some(Duration::from_secs(99)),
                ..VideoPlayerSpec::new("The film").with_scrub_preview(preview)
            },
            || {
                Text("Poster", Modifier::empty(), TextStyle::default());
            },
            || {
                Text("Save", Modifier::empty(), TextStyle::default());
            },
        );
    })
}

#[test]
fn a_video_shows_a_poster_and_a_spinner_until_its_picture_comes() {
    let _bars = system_bars();
    let film = film();
    let mut robot = video(&film);
    assert!(find(&mut robot, "Loading").is_some());
    assert!(robot.find_by_text("Poster").exists());
    assert!(
        robot.find_by_text("0:00 / 1:39").exists(),
        "the stated length"
    );
    assert!(robot.find_by_text("The film").exists());
    assert!(robot.find_by_text("Save").exists());

    film.arrive();
    film.sink.notify_rendered_first_frame();
    pass(&mut robot, 30);
    assert!(find(&mut robot, "Loading").is_none());
    assert!(!robot.find_by_text("Poster").exists());
    assert!(robot.find_by_text("0:20 / 1:40").exists());
}

#[test]
fn a_finger_on_the_time_line_seeks_one_time_when_it_lets_go() {
    let _bars = system_bars();
    let film = film();
    let mut robot = video(&film);
    film.arrive();
    pass(&mut robot, 30);

    let line = find(&mut robot, "Position")
        .expect("the time line")
        .target_bounds();
    let y = line.y + line.height * 0.5;
    robot.mouse_move(line.x + line.width * 0.25, y);
    robot.mouse_down();
    for step in 0..=10 {
        let fraction = 0.25 + 0.05 * step as f32;
        robot.mouse_move(line.x + line.width * fraction, y);
        pass(&mut robot, 1);
    }
    assert!(robot.find_by_text("1:15 / 1:40").exists(), "the held place");
    assert!(film.seeks().is_empty(), "a held place loads nothing");
    assert!(find(&mut robot, "Video preview").is_none());
    robot.mouse_up();
    pass(&mut robot, 30);
    let seeks = film.seeks();
    assert_eq!(seeks.len(), 1, "{seeks:?}");
    assert!(seeks[0].abs_diff(Duration::from_secs(75)) < Duration::from_millis(500));
    assert!(robot.find_by_text("1:15 / 1:40").exists());
}

#[test]
fn the_buttons_the_picture_and_the_keys_drive_the_video() {
    let _bars = system_bars();
    let film = film();
    let mut robot = video(&film);
    film.arrive();
    film.sink.notify_rendered_first_frame();
    pass(&mut robot, 30);
    assert!(film.player.play_when_ready());

    tap(&mut robot, "Pause");
    assert!(!film.player.play_when_ready());
    tap(&mut robot, "Play");
    assert!(film.player.play_when_ready());
    robot.click_at(200.0, 300.0);
    pass(&mut robot, 30);
    assert!(!film.player.play_when_ready(), "a tap on the picture");
    robot
        .shell_mut()
        .on_key_event(&KeyEvent::key_down(Key::Spacebar, " "));
    pass(&mut robot, 30);
    assert!(film.player.play_when_ready(), "the space bar");

    tap(&mut robot, "Mute");
    assert!(film.player.is_muted());
    tap(&mut robot, "Unmute");
    assert!(!film.player.is_muted());

    for expected in [1.5, 2.0, 0.5, 1.0] {
        let shown = film.player.playback_parameters().speed;
        tap(&mut robot, &format!("{shown}\u{d7}"));
        assert_eq!(film.player.playback_parameters().speed, expected);
    }
}

fn double_tap(robot: &mut Robot, x: f32, y: f32) {
    robot.click_at(x, y);
    pass(robot, 2);
    robot.click_at(x, y);
    pass(robot, 2);
}

fn assert_seek_near(actual: Duration, expected: Duration) {
    assert!(
        actual.abs_diff(expected) < Duration::from_millis(500),
        "expected seek near {expected:?}, got {actual:?}"
    );
}

#[test]
fn double_tapping_picture_edges_and_arrow_keys_seek_the_video() {
    let _bars = system_bars();
    let film = film();
    let mut robot = video(&film);
    film.arrive();
    film.sink.notify_rendered_first_frame();
    pass(&mut robot, 30);
    assert!(film.player.play_when_ready());

    double_tap(&mut robot, 60.0, 300.0);
    let seeks = film.seeks();
    assert_eq!(seeks.len(), 1);
    assert_seek_near(seeks[0], Duration::from_secs(10));
    assert!(film.player.play_when_ready(), "edge seek keeps playing");
    assert!(robot.find_by_text("-10s").exists());

    pass(&mut robot, 50);
    assert!(
        !robot.find_by_text("-10s").exists(),
        "the seek badge clears after its pause"
    );

    double_tap(&mut robot, 340.0, 300.0);
    let seeks = film.seeks();
    assert_eq!(seeks.len(), 2);
    assert_seek_near(seeks[1], Duration::from_secs(20));
    assert!(robot.find_by_text("+10s").exists());

    double_tap(&mut robot, 340.0, 300.0);
    let seeks = film.seeks();
    assert_eq!(seeks.len(), 3);
    assert_seek_near(seeks[2], Duration::from_secs(30));
    assert!(robot.find_by_text("+20s").exists());

    robot
        .shell_mut()
        .on_key_event(&KeyEvent::key_down(Key::J, "j"));
    pass(&mut robot, 2);
    let seeks = film.seeks();
    assert_eq!(seeks.len(), 4);
    assert_seek_near(seeks[3], Duration::from_secs(20));
    assert!(robot.find_by_text("-10s").exists());

    robot
        .shell_mut()
        .on_key_event(&KeyEvent::key_down(Key::L, "l"));
    pass(&mut robot, 2);
    let seeks = film.seeks();
    assert_eq!(seeks.len(), 5);
    assert_seek_near(seeks[4], Duration::from_secs(30));
    assert!(robot.find_by_text("+10s").exists());

    // Focus the picture via Tab and verify arrow keys seek while focused on it.
    robot
        .shell_mut()
        .on_key_event(&KeyEvent::key_down(Key::Tab, "Tab"));
    pass(&mut robot, 2);
    robot
        .shell_mut()
        .on_key_event(&KeyEvent::key_down(Key::DirectionLeft, "ArrowLeft"));
    pass(&mut robot, 2);
    let seeks = film.seeks();
    assert_eq!(seeks.len(), 6);
    assert_seek_near(seeks[5], Duration::from_secs(20));

    robot
        .shell_mut()
        .on_key_event(&KeyEvent::key_down(Key::DirectionRight, "ArrowRight"));
    pass(&mut robot, 2);
    let seeks = film.seeks();
    assert_eq!(seeks.len(), 7);
    assert_seek_near(seeks[6], Duration::from_secs(30));

    pass(&mut robot, 30);
    double_tap(&mut robot, 200.0, 300.0);
    pass(&mut robot, 5);
    assert!(!film.player.play_when_ready(), "center double tap pauses");
}

#[test]
fn pinch_zoom_scales_the_video_and_double_tap_or_reset_pill_restores_it() {
    let _bars = system_bars();
    let film = film();
    let mut robot = video(&film);
    film.arrive();
    film.sink.notify_rendered_first_frame();
    pass(&mut robot, 30);
    assert!(find(&mut robot, "Reset zoom").is_none());

    robot.mouse_move(200.0, 300.0);
    assert!(robot.shell_mut().pointer_zoomed(2.0));
    pass(&mut robot, 5);
    assert!(find(&mut robot, "Reset zoom").is_some());
    assert!(robot.find_by_text("2.0\u{d7}").exists());

    // Double-tapping while zoomed resets zoom without seeking or pausing.
    double_tap(&mut robot, 60.0, 300.0);
    pass(&mut robot, 30);
    assert!(find(&mut robot, "Reset zoom").is_none());
    assert!(film.seeks().is_empty(), "zoom reset must not seek");
    assert!(film.player.play_when_ready(), "zoom reset must not pause");

    // Zoom in again and reset through the top-end glass pill.
    robot.mouse_move(200.0, 300.0);
    assert!(robot.shell_mut().pointer_zoomed(1.8));
    pass(&mut robot, 5);
    assert!(robot.find_by_text("1.8\u{d7}").exists());
    tap(&mut robot, "Reset zoom");
    assert!(find(&mut robot, "Reset zoom").is_none());
    assert!(film.player.play_when_ready(), "reset pill must not pause");
}

#[test]
fn a_file_without_a_codec_says_so() {
    let _bars = system_bars();
    let film = film();
    let mut robot = video(&film);
    film.sink
        .report_error(PlayerError::Unsupported("theora".into()));
    pass(&mut robot, 30);
    assert!(find(&mut robot, "Loading").is_none());
    assert!(robot.find_by_text("This item does not play here").exists());
}

#[test]
fn audio_time_wraps_below_the_title_only_when_space_runs_out() {
    let _bars = system_bars();
    let player = film().player;
    let mut robot = create_headless_robot_test(320, 480, move || {
        AudioPlayerBar(
            player.clone(),
            Modifier::empty(),
            AudioPlayerSpec {
                title: "Sample field recording".into(),
                artist: Some("River".into()),
                stated_duration: Some(Duration::from_secs(82)),
            },
            || {
                for action in ["Queue", "Close"] {
                    Text(
                        action,
                        Modifier::empty().size_points(30.0, 30.0),
                        TextStyle::default(),
                    );
                }
            },
        );
    });
    robot.shell_mut().set_semantics_enabled(true);
    for (width, scale, wraps) in [(320.0, 1.0, true), (560.0, 1.0, false), (560.0, 1.5, true)] {
        robot.shell_mut().set_viewport(width, 480.0);
        robot.shell_mut().set_font_scale(scale);
        robot.wait_for_idle();
        let name = find(&mut robot, "Sample field recording — River")
            .expect("the complete name for screen readers")
            .target_bounds();
        let time = find(&mut robot, "0:00 / 1:22")
            .expect("the time")
            .target_bounds();
        if wraps {
            assert!(time.y >= name.y + name.height, "{name:?} {time:?}");
            assert!(name.width >= time.width, "{name:?} {time:?}");
        } else {
            assert!(time.x >= name.x + name.width, "{name:?} {time:?}");
            assert!(time.y < name.y + name.height, "{name:?} {time:?}");
        }
    }
}

#[test]
fn the_next_item_takes_the_place_of_the_playing_one() {
    let _bars = system_bars();
    let film = film();
    let player = film.player.clone();
    let address = Rc::new(Cell::new(None));
    let slot = Rc::clone(&address);
    let mut robot = screen(move || {
        let state = cranpose_core::rememberMutableStateOf(|| "https://example.com/1.mp3");
        slot.set(Some(state));
        PlayMedia(
            player.clone(),
            MediaItem::new(state.value()),
            MediaPlayback::Loop,
        );
        AudioPlayerBar(
            player.clone(),
            Modifier::empty(),
            AudioPlayerSpec {
                title: "A song".into(),
                artist: Some("A singer".into()),
                stated_duration: Some(Duration::from_secs(3_723)),
            },
            || {
                Text("Close", Modifier::empty(), TextStyle::default());
            },
        );
    });
    assert_eq!(film.player.repeat_mode(), RepeatMode::One);
    assert!(film.player.is_muted(), "a loop has no sound");
    assert!(find(&mut robot, "Loading").is_some());
    assert!(robot.find_by_text("A song \u{2014} A singer").exists());
    assert!(robot.find_by_text("0:00 / 1:02:03").exists());
    assert!(robot.find_by_text("Close").exists());

    let playing = |film: &Film| film.player.current_media_item().map(|item| item.uri);
    assert_eq!(playing(&film).as_deref(), Some("https://example.com/1.mp3"));
    address
        .get()
        .expect("the address")
        .set("https://example.com/2.mp3");
    pass(&mut robot, 5);
    assert_eq!(playing(&film).as_deref(), Some("https://example.com/2.mp3"));

    film.sink
        .report_error(PlayerError::Unsupported("wma".into()));
    pass(&mut robot, 5);
    assert!(robot.find_by_text("This item does not play here").exists());
}

struct Song;

impl MediaByteSource for Song {
    fn size(&self) -> u64 {
        1 << 20
    }

    fn read_at(&self, _: u64, _: &mut [u8], _: Duration) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::TimedOut.into())
    }
}

type Whole = fn(Player);

fn video_of(player: Player) {
    VideoPlayer(
        player,
        Modifier::empty().fill_max_size(),
        VideoPlayerSpec::new("The film"),
        || {},
        || {},
    );
}

fn bar_of(player: Player) {
    AudioPlayerBar(player, Modifier::empty(), AudioPlayerSpec::default(), || {});
}

#[test]
fn replacing_a_ready_or_ended_item_opens_one_stream_at_the_saved_position() {
    let _bars = system_bars();
    let factory = TestFactory::new();
    let players = Arc::clone(&factory);
    let request = Rc::new(Cell::new(None));
    let slot = Rc::clone(&request);
    let mut robot = screen(move || {
        let seconds = cranpose_core::rememberMutableStateOf(|| 0_u64);
        slot.set(Some(seconds));
        let players = Arc::clone(&players) as Arc<dyn PlayerBackendFactory>;
        let player = rememberPlayerWith(|builder| builder.with_backend_factory(players));
        let position = seconds.value();
        PlayMediaAt(
            player,
            MediaItem::new(format!("https://example.com/{position}.mp4")),
            MediaPlayback::Once,
            Duration::from_secs(position),
        );
    });
    let request = request.get().expect("screen");
    for (state, position) in [(PlayerState::Ready, 21), (PlayerState::Ended, 42)] {
        factory.sink().set_playback_state(state);
        request.set(position);
        robot.wait_for_idle();
    }
    assert_eq!(
        *factory.starts.lock().expect("stream starts"),
        [
            Duration::ZERO,
            Duration::from_secs(21),
            Duration::from_secs(42)
        ]
    );
}

#[test]
fn a_closed_player_lets_go_of_its_item() {
    let _bars = system_bars();
    for whole in [video_of as Whole, bar_of] {
        let song = Arc::new(Song);
        let kept = Arc::downgrade(&song);
        let item = Rc::new(RefCell::new(Some(MediaItem::from_source(
            song,
            "video/mp4",
        ))));
        let factory = TestFactory::new();
        let open = Rc::new(Cell::new(None));
        let (slot, shown, players) = (Rc::clone(&open), Rc::clone(&item), Arc::clone(&factory));
        let mut robot = screen(move || {
            let state = cranpose_core::rememberMutableStateOf(|| true);
            slot.set(Some(state));
            if !state.value() {
                return;
            }
            let players = Arc::clone(&players) as Arc<dyn PlayerBackendFactory>;
            let player = rememberPlayerWith(|builder| builder.with_backend_factory(players));
            if let Some(item) = shown.borrow().clone() {
                PlayMedia(player.clone(), item, MediaPlayback::Once);
            }
            whole(player);
        });
        item.take();
        open.get().expect("the screen").set(false);
        pass(&mut robot, 60);
        factory.forget_sink();
        assert_eq!(kept.strong_count(), 0, "the closed player keeps its item");
    }
}

#[test]
fn a_scrub_preview_lives_for_one_drag_and_leaves_the_film_in_place() {
    use std::sync::atomic::Ordering;
    let _bars = system_bars();
    let previews = TestFactory::new();
    let film = film();
    let mut robot = video_with_preview(&film, true);
    film.arrive();
    pass(&mut robot, 30);
    assert!(find(&mut robot, "Video preview").is_none());
    let line = find(&mut robot, "Position")
        .expect("slider")
        .target_bounds();
    let y = line.y + line.height / 2.0;
    let previous = cranpose::platform_player_factory();
    cranpose::set_platform_player_factory(Arc::clone(&previews) as Arc<dyn PlayerBackendFactory>);
    robot.mouse_move(line.x + line.width * 0.25, y);
    robot.mouse_down();
    pass(&mut robot, 10);
    if let Some(factory) = previous {
        cranpose::set_platform_player_factory(factory);
    } else {
        cranpose::clear_platform_player_factory();
    }
    let before = find(&mut robot, "Video preview")
        .expect("left preview")
        .target_bounds();
    robot.mouse_move(line.x + line.width * 0.95, y);
    pass(&mut robot, 10);
    let after = find(&mut robot, "Video preview")
        .expect("right preview")
        .target_bounds();
    assert!(before.x < after.x && after.x + after.width <= 400.0);
    assert!(after.y + after.height <= line.y);
    assert_eq!(previews.live.load(Ordering::Acquire), 1);
    assert!(film.seeks().is_empty());
    previews
        .sink()
        .report_error(PlayerError::Decoder("no second decoder".into()));
    pass(&mut robot, 10);
    assert!(find(&mut robot, "Video preview").is_none());
    assert!(film.player.player_error().is_none());
    robot.mouse_up();
    pass(&mut robot, 30);
    assert_eq!(film.seeks().len(), 1);
    assert!(find(&mut robot, "Video preview").is_none());
    assert!(previews.released.load(Ordering::Acquire));
}
