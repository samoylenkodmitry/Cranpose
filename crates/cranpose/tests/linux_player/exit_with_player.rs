// Ends processes at the moment their player works in the video driver. The driver frees its global
// state while a process exits, so a player thread still inside it crashes the process.

use std::{
    env,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use super::support::{
    AudioRole, MediaItem, Player, PlayerState, generate_two_color_mp4, install_player,
    temp_test_dir, uri_for_path, wait_polling,
};

const PLAY_THEN_EXIT: &str = "play-then-exit";
const EXITS_PER_WAY: u32 = 12;
const ROUNDS: usize = 4;
const PLAYERS: usize = 6;
const SLOW_EXIT: Duration = Duration::from_secs(1);
const WAIT_TIMEOUT: Duration = Duration::from_secs(12);

// Plays and exits when this process is a child of `every_exit_is_clean`.
pub(super) fn is_child() -> bool {
    let args: Vec<String> = env::args().collect();
    let [_, mode, media, end, delay_ms] = args.as_slice() else {
        return false;
    };
    if mode != PLAY_THEN_EXIT {
        return false;
    }
    install_player();
    let players: Vec<Player> = (0..PLAYERS).map(|_| play(Path::new(media))).collect();
    assert!(
        wait_polling(WAIT_TIMEOUT, || players
            .iter()
            .all(|player| player.playback_state() == PlayerState::Ready)),
        "the child's players never got ready"
    );
    match end.as_str() {
        "released" => players.iter().for_each(Player::release),
        // The frames from the key frame to this position keep every player in the driver.
        "seeking" => players
            .iter()
            .for_each(|player| player.seek_to(Duration::from_millis(1450))),
        _ => panic!("no such way to end: {end}"),
    }
    // An application keeps its player in a static or in a view model that nothing drops at exit.
    players.leak();
    let delay = Duration::from_millis(delay_ms.parse().expect("a delay in milliseconds"));
    #[expect(
        clippy::disallowed_methods,
        reason = "spreads the exits over the time in which the player closes"
    )]
    thread::sleep(delay);
    true
}

fn play(media: &Path) -> Player {
    let player = Player::builder()
        .with_audio_role(AudioRole::Muted)
        .build()
        .expect("build a player of the child");
    player.set_media_item(MediaItem::new(uri_for_path(media)));
    player.prepare();
    player.play();
    player
}

pub(super) fn every_exit_is_clean(ffmpeg: &Path) {
    let dir = temp_test_dir("cranpose-linux-player", "exit");
    let media = dir.join("exit.mp4");
    generate_two_color_mp4(ffmpeg, &media);
    for end in ["seeking", "released"].repeat(ROUNDS) {
        let children: Vec<(u32, Child)> = (0..EXITS_PER_WAY)
            .map(|delay_ms| (delay_ms, spawn_child(&media, end, delay_ms)))
            .collect();
        let crashed: Vec<String> = children
            .into_iter()
            .filter_map(|(delay_ms, mut child)| {
                let status = child.wait().expect("wait for the child");
                (!status.success()).then(|| format!("{delay_ms} ms: {status}"))
            })
            .collect();
        assert!(
            crashed.is_empty(),
            "{} of {EXITS_PER_WAY} processes crashed at exit with a {end} player: {crashed:?}",
            crashed.len()
        );
    }
    let fast = (0..3).any(|_| {
        let start = Instant::now();
        let status = spawn_child(&media, "released", 0)
            .wait()
            .expect("wait for the child");
        status.success() && start.elapsed() < SLOW_EXIT
    });
    assert!(fast, "a process waits for its closed player at exit");
    drop(std::fs::remove_dir_all(&dir));
}

fn spawn_child(media: &PathBuf, end: &str, delay_ms: u32) -> Child {
    Command::new(env::current_exe().expect("the path of this test"))
        .arg(PLAY_THEN_EXIT)
        .arg(media)
        .arg(end)
        .arg(delay_ms.to_string())
        .stdout(Stdio::null())
        .spawn()
        .expect("start the child")
}
