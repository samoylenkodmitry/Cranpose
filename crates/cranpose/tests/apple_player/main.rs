#[macro_use]
#[path = "../../../coroflow/tests/support/main_thread_test.rs"]
mod main_thread_test;

#[cfg(not(target_os = "macos"))]
fn apple_player_e2e() {}

#[cfg(target_os = "macos")]
fn apple_player_e2e() {
    macos::run_all();
}

main_thread_test!(apple_player_e2e);

#[cfg(target_os = "macos")]
#[path = "../support/player_e2e.rs"]
mod support;

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        fs,
        path::Path,
        sync::atomic::Ordering,
        time::{Duration, Instant},
    };

    use objc2_foundation::{NSDate, NSRunLoop};

    use super::support::{
        AudioRole, Color, HEIGHT, MediaItem, PlaybackParameters, Player, PlayerState,
        SubtitleConfiguration, TrackType, VideoCodec, VideoContainer, WIDTH,
        a_film_with_a_missing_middle_plays_and_lets_go, create_shutter_view as make_shutter_view,
        ffmpeg_binary, generate_film, generate_hdr_hevc_mp4, generate_two_color_mp4,
        generate_vod_hls, install_player, pixel_rgba, player_capabilities,
        sound_files_play_from_a_source, spawn_static_http_server, temp_test_dir as make_temp_dir,
        uri_for_path, video_surface_supported,
    };

    const WAIT_TIMEOUT: Duration = Duration::from_secs(10);

    fn temp_test_dir(tag: &str) -> std::path::PathBuf {
        make_temp_dir("cranpose-apple-player", tag)
    }

    pub(super) fn run_all() {
        capabilities_probe_reports_containers_and_codecs();
        if let Some(ffmpeg) = ffmpeg_binary() {
            local_mp4_renders_to_metal_content_frame_with_seek_and_subtitles(&ffmpeg);
            http_hls_with_custom_headers_and_in_memory_bytes(&ffmpeg);
            hdr_hevc_pq_and_hlg_render_to_metal(&ffmpeg);
            let dir = temp_test_dir("source");
            let film = dir.join("film.mp4");
            generate_film(&ffmpeg, &film);
            a_film_with_a_missing_middle_plays_and_lets_go(&film, |done| wait_pumping(done));
            drop(fs::remove_dir_all(&dir));
            sound_files_play_from_a_source(&ffmpeg, |done| wait_pumping(done));
        }
    }

    fn pump_main_runloop(duration: Duration) {
        let until = NSDate::dateWithTimeIntervalSinceNow(duration.as_secs_f64());
        NSRunLoop::mainRunLoop().runUntilDate(&until);
    }

    fn wait_pumping(mut cond: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + WAIT_TIMEOUT;
        while Instant::now() < deadline {
            if cond() {
                return true;
            }
            pump_main_runloop(Duration::from_millis(8));
        }
        cond()
    }

    fn capabilities_probe_reports_containers_and_codecs() {
        install_player();
        let caps = player_capabilities();
        assert!(
            caps.zero_copy_gpu,
            "Apple backend must report zero-copy GPU"
        );
        assert!(caps.hdr_10bit, "Apple backend must report 10-bit HDR");
        assert!(
            caps.supports_container(VideoContainer::Mp4),
            "Apple backend must support MP4"
        );
        assert!(
            caps.supports_container(VideoContainer::FragmentedMp4),
            "Apple backend must support fragmented MP4"
        );
        assert!(
            caps.supports_container(VideoContainer::Hls),
            "Apple backend must support HLS"
        );
        assert!(
            caps.supports_video_codec(VideoCodec::H264),
            "Apple backend must support H.264"
        );
        assert!(
            caps.supports_video_codec(VideoCodec::Hevc),
            "Apple backend must support HEVC"
        );
        assert!(
            caps.supports_hardware_video_codec(VideoCodec::H264),
            "Apple hardware must decode H.264"
        );
    }

    fn create_shutter_view(player: Player) -> cranpose::embedded_view::EmbeddedView {
        make_shutter_view(player, Color::rgb(0.2, 0.2, 0.9))
    }

    fn wait_for_mp4_center_pixel(
        view: &mut cranpose::embedded_view::EmbeddedView,
        pixels: &mut Vec<u8>,
        player: &Player,
        label: &str,
        mut matches: impl FnMut([u8; 4]) -> bool,
    ) {
        let mut last = [0_u8; 4];
        let matched = wait_pumping(|| {
            view.draw(pixels).expect(label);
            let center = pixel_rgba(pixels, WIDTH, WIDTH / 2, HEIGHT / 2);
            last = center;
            matches(center)
        });
        assert!(
            matched,
            "{label}; last={last:?}, rendered_first_frame={}, pos={:?}, state={:?}, err={:?}, stats={:?}",
            player.rendered_first_frame(),
            player.current_position(),
            player.playback_state(),
            player.player_error(),
            player.decoded_frames().map(|f| f.stats()),
        );
    }

    fn assert_mp4_playback_advances(
        view: &mut cranpose::embedded_view::EmbeddedView,
        pixels: &mut Vec<u8>,
        player: &Player,
    ) {
        let paused_decoded = player.decoded_frames().map_or(0, |f| f.stats().decoded);
        player.play();
        assert!(
            wait_pumping(|| {
                view.draw(pixels).expect("play draw");
                let decoded = player.decoded_frames().map_or(0, |f| f.stats().decoded);
                decoded > paused_decoded
                    && (player.current_position() > Duration::ZERO
                        || player.playback_state() == PlayerState::Ended)
            }),
            "expected active MP4 playback to advance; paused_decoded={paused_decoded}, stats={:?}, pos={:?}, state={:?}, err={:?}",
            player.decoded_frames().map(|f| f.stats()),
            player.current_position(),
            player.playback_state(),
            player.player_error(),
        );
    }

    fn assert_mp4_metadata(player: &Player) {
        assert_eq!(
            (player.video_size().width, player.video_size().height),
            (WIDTH, HEIGHT),
            "reported video size must match MP4 dimensions"
        );
        let dur = player.duration().expect("mp4 duration");
        assert!(
            dur >= Duration::from_millis(1800) && dur <= Duration::from_millis(2500),
            "expected ~2s MP4 duration, got {dur:?}"
        );
        let tracks = player.current_tracks();
        assert!(
            tracks.contains_type(TrackType::Video),
            "expected video track"
        );
        assert!(
            tracks.contains_type(TrackType::Audio),
            "expected audio track"
        );
        assert!(
            tracks.contains_type(TrackType::Text),
            "expected sidecar text track"
        );
    }

    fn local_mp4_renders_to_metal_content_frame_with_seek_and_subtitles(ffmpeg: &Path) {
        assert!(
            video_surface_supported(),
            "macOS Metal build must support PlayerSurface"
        );
        install_player();

        let dir = temp_test_dir("mp4");
        let mp4_path = dir.join("clip.mp4");
        let vtt_path = dir.join("subs.vtt");
        generate_two_color_mp4(ffmpeg, &mp4_path);
        fs::write(
            &vtt_path,
            "WEBVTT\n\n00:00:00.000 --> 00:00:00.900\nFirst second green\n\n00:00:01.000 --> 00:00:02.000\nSecond second red\n",
        )
        .expect("write vtt");

        let player = Player::builder()
            .with_audio_role(AudioRole::Muted)
            .build()
            .expect("apple player");
        let item = MediaItem::new(uri_for_path(&mp4_path)).with_subtitle(
            SubtitleConfiguration::new(uri_for_path(&vtt_path))
                .with_mime_type("text/vtt")
                .with_language("en")
                .with_label("English"),
        );
        player.set_media_item(item);

        let mut view = create_shutter_view(player.clone());
        let mut pixels = Vec::new();
        view.draw(&mut pixels).expect("shutter draw");
        let shutter_px = pixel_rgba(&pixels, WIDTH, WIDTH / 2, HEIGHT / 2);
        assert!(
            shutter_px[2] > 180 && shutter_px[1] < 100,
            "expected blue shutter before first video frame, got {shutter_px:?}"
        );

        let started = Instant::now();
        // Prepare paused at 0s so cold shader compilation under parallel CI load
        // cannot race AVPlayer past the 1s green half into the 1..2s red half.
        player.prepare();
        wait_for_mp4_center_pixel(
            &mut view,
            &mut pixels,
            &player,
            "expected Metal zero-copy green frame",
            |center| {
                player.rendered_first_frame() && center[1] > 160 && center[0] < 90 && center[2] < 90
            },
        );
        let ttff = started.elapsed();
        #[expect(
            clippy::print_stderr,
            reason = "records measured TTFF in harness-less test"
        )]
        {
            eprintln!(
                "apple_player MP4 TTFF: {:.1} ms",
                ttff.as_secs_f64() * 1000.0
            );
        }
        assert_mp4_metadata(&player);

        assert_mp4_playback_advances(&mut view, &mut pixels, &player);

        player.pause();
        player.set_playback_parameters(PlaybackParameters::with_speed(1.5));
        player.seek_to(Duration::from_millis(1400));
        wait_for_mp4_center_pixel(
            &mut view,
            &mut pixels,
            &player,
            "expected red GPU frame after seek to 1.4s",
            |center| center[0] > 160 && center[1] < 90 && center[2] < 90,
        );
        assert!(
            wait_pumping(|| {
                player
                    .current_cues()
                    .cues
                    .iter()
                    .any(|cue| cue.text.contains("Second second red"))
            }),
            "expected WebVTT cue for second half after paused seek"
        );

        player.release();
        drop(fs::remove_dir_all(&dir));
    }

    fn http_hls_with_custom_headers_and_in_memory_bytes(ffmpeg: &Path) {
        install_player();
        let dir = temp_test_dir("hls-mem");
        let _playlist = generate_vod_hls(ffmpeg, &dir);
        let (base_url, saw_header, stop) =
            spawn_static_http_server(dir.clone(), "x-cranpose-token: secret-42");

        let hls_player = Player::builder()
            .with_audio_role(AudioRole::Muted)
            .build()
            .expect("hls player");
        hls_player.set_media_item(
            MediaItem::new(format!("{base_url}/stream.m3u8"))
                .with_header("X-Cranpose-Token", "secret-42"),
        );
        hls_player.prepare();
        hls_player.play();

        assert!(
            wait_pumping(|| {
                hls_player.playback_state() == PlayerState::Ready
                    && hls_player
                        .decoded_frames()
                        .and_then(|f| f.latest_frame())
                        .is_some()
            }),
            "expected AVPlayer HTTP HLS playback to decode a zero-copy VideoFrame (state={:?}, err={:?})",
            hls_player.playback_state(),
            hls_player.player_error(),
        );
        assert!(
            saw_header.load(Ordering::Acquire),
            "expected custom HTTP header X-Cranpose-Token on AVURLAsset HLS request"
        );
        hls_player.release();
        stop.store(true, Ordering::Release);

        let mp4_path = dir.join("mem.mp4");
        generate_two_color_mp4(ffmpeg, &mp4_path);
        let bytes = fs::read(&mp4_path).expect("read mp4 bytes");
        let mem_player = Player::builder()
            .with_audio_role(AudioRole::Muted)
            .build()
            .expect("mem player");
        mem_player.set_media_item(MediaItem::from_bytes(bytes, "video/mp4"));
        mem_player.prepare();
        mem_player.play();

        assert!(
            wait_pumping(|| {
                mem_player.playback_state() == PlayerState::Ready
                    && mem_player
                        .decoded_frames()
                        .and_then(|f| f.latest_frame())
                        .is_some()
            }),
            "expected in-memory MediaItem::from_bytes playback to decode a zero-copy VideoFrame (state={:?}, err={:?})",
            mem_player.playback_state(),
            mem_player.player_error(),
        );
        mem_player.release();
        drop(fs::remove_dir_all(&dir));
    }

    fn hdr_hevc_pq_and_hlg_render_to_metal(ffmpeg: &Path) {
        install_player();
        let dir = temp_test_dir("hdr");
        for (label, color_hex, trc, expect_r, expect_b) in [
            ("PQ", "0xff8800", "smpte2084", true, false),
            ("HLG", "0x00ccff", "arib-std-b67", false, true),
        ] {
            let clip_path = dir.join(format!("hdr_{label}.mp4"));
            if !generate_hdr_hevc_mp4(ffmpeg, &clip_path, color_hex, trc) {
                continue;
            }
            let player = Player::builder()
                .with_audio_role(AudioRole::Muted)
                .build()
                .expect("hdr player");
            player.set_media_item(MediaItem::new(uri_for_path(&clip_path)));
            let mut view = create_shutter_view(player.clone());
            let mut pixels = Vec::new();
            player.prepare();
            player.play();
            let mut rendered = [0_u8; 4];
            let ok = wait_pumping(|| {
                view.draw(&mut pixels).expect("hdr draw");
                let center = pixel_rgba(&pixels, WIDTH, WIDTH / 2, HEIGHT / 2);
                rendered = center;
                let matches = if expect_r {
                    center[0] > 140 && center[2] < 120
                } else if expect_b {
                    center[2] > 140 && center[0] < 120
                } else {
                    false
                };
                player.rendered_first_frame() && matches
            });
            assert!(
                ok,
                "Apple Metal HDR {label} 10-bit clip failed to tone-map/render; last center={rendered:?}"
            );
            #[expect(
                clippy::print_stderr,
                reason = "records measured Metal HDR pixel output in harness-less test"
            )]
            {
                eprintln!("apple_player HDR {label} center={rendered:?}");
            }
            player.release();
        }
        drop(fs::remove_dir_all(&dir));
    }
}
