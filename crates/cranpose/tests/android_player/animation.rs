// The device runner supplies a silent fast-start MP4 with its first seconds in the first
// two thirds of the file. The last part stays on the server throughout playback.
use std::{fs, path::Path, sync::mpsc, time::Duration};

use cranpose_services::{AudioRole, MediaCache, MediaItem, Player, PlayerEvent};

pub(super) fn plays_before_the_tail(file: &Path, timeout: Duration) {
    let bytes = fs::read(file).expect("silent animation");
    let size = bytes.len() as u64;
    let part = size / 3;
    let dir = file.with_extension(format!("cache-{}", std::process::id()));
    fs::create_dir(&dir).expect("new test directory");
    let cache = MediaCache::open(&dir, size * 2).expect("empty cache");
    let clip = cache.open_media("animation", size, part);
    let demand = clip.take_demand().expect("new source");
    for (i, data) in bytes.chunks(part as usize).take(2).enumerate() {
        demand.deliver(i as u64, data.to_vec()).expect("part");
    }

    let player = Player::builder()
        .with_audio_role(AudioRole::Muted)
        .build()
        .expect("Android player");
    let (tx, rx) = mpsc::channel();
    let _listener = player.observe_events(move |event| {
        if matches!(event, PlayerEvent::VideoFramesChanged) {
            let _ = tx.send(());
        }
    });
    player.set_media_item(MediaItem::from_source(clip.clone(), "video/mp4"));
    player.prepare();
    player.play();
    rx.recv_timeout(timeout).expect("video track opened");
    let frames = player.decoded_frames().expect("video frames");
    let mut seen = Vec::new();
    let playback = async {
        loop {
            frames.wait_for_frame().await;
            if let Some(frame) = frames.latest_frame() {
                let pts = frame.info().timestamp;
                seen.push(pts);
                if pts >= Duration::from_secs(2) {
                    return;
                }
            }
        }
    };
    pollster::block_on(coroflow::with_timeout(timeout, playback))
        .unwrap_or_else(|_| panic!("animation stalled after {seen:?}"));
    assert!(
        seen.first()
            .is_some_and(|pts| *pts < Duration::from_secs(1)),
        "missing opening frames: {seen:?}"
    );
    assert!(
        seen.windows(2)
            .all(|pair| pair[1] > pair[0] && pair[1] - pair[0] < Duration::from_secs(1)),
        "motion interrupted: {seen:?}"
    );
    assert!(clip.loaded_bytes() < size);
    player.release();
    drop((demand, clip, cache));
    fs::remove_dir_all(dir).expect("clean fixture cache");
}
