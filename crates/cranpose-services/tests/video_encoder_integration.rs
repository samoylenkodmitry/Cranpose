use std::time::Duration;

use cranpose_services::{
    AccessUnit, ColorPrimaries, ColorRange, DecoderConfig, DecoderOutput, EncodeFrame, EncodedUnit,
    EncoderConfig, EncoderError, EncoderInputFormat, KeyframeRequest, VideoCodec, VideoColorInfo,
    VideoDecoder, VideoEncoder, VideoRotation,
};

fn gradient_rgba(width: u32, height: u32, phase: u8) -> Vec<u8> {
    let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height as usize {
        for x in 0..width as usize {
            let idx = (y * width as usize + x) * 4;
            out[idx] = u8::try_from((x + usize::from(phase)) % 256).unwrap_or(0);
            out[idx + 1] = u8::try_from((y + usize::from(phase)) % 256).unwrap_or(0);
            out[idx + 2] = u8::try_from(((x + y) / 2) % 256).unwrap_or(0);
            out[idx + 3] = 255;
        }
    }
    out
}

#[test]
fn video_encoder_rejects_invalid_dimensions() {
    let cfg = EncoderConfig::new(VideoCodec::H264, 15, 16);
    assert!(matches!(
        VideoEncoder::new(cfg),
        Err(EncoderError::InvalidFrame(_) | EncoderError::Unavailable)
    ));
}

#[test]
fn video_encoder_round_trips_h264_and_dynamic_decoder_rotation() {
    if !VideoEncoder::is_available(VideoCodec::H264) {
        return;
    }
    // A player takes untagged pictures of this size for BT.709.
    let width = 1280u32;
    let height = 720u32;
    let cfg = EncoderConfig::new(VideoCodec::H264, width, height)
        .with_fps(30)
        .with_bitrate_bps(600_000)
        .with_keyframe_interval(60);
    let mut encoder = match VideoEncoder::new(cfg) {
        Ok(enc) => enc,
        Err(EncoderError::Unavailable) => return,
        Err(err) => panic!("hardware H.264 encoder should open: {err}"),
    };

    let mut all_units = Vec::new();
    for i in 0..6u8 {
        let rgba = gradient_rgba(width, height, i.wrapping_mul(17));
        if i == 4 {
            encoder
                .set_bitrate(900_000)
                .expect("live bitrate update succeeds");
            encoder.request_keyframe();
        }
        let units = encoder
            .encode(EncodeFrame {
                width,
                height,
                format: EncoderInputFormat::Rgba8,
                data: &rgba,
                timestamp: Duration::from_micros(u64::from(i) * 33_333),
                keyframe: KeyframeRequest::Auto,
            })
            .expect("encode succeeds");
        all_units.extend(units);
    }

    assert!(
        !all_units.is_empty(),
        "encoder emitted at least one H.264 AU"
    );
    assert!(all_units[0].is_keyframe, "first emitted frame must be IDR");
    assert!(
        all_units[0].data.starts_with(&[0, 0, 0, 1]),
        "output must be Annex-B"
    );

    let Ok(mut decoder) = VideoDecoder::new(DecoderConfig::new(
        VideoCodec::H264,
        width,
        height,
        DecoderOutput::Frames { depth: 4 },
    )) else {
        return;
    };
    let frames = decoder.frames();

    decoder.set_rotation(VideoRotation::Degrees90);
    for (idx, unit) in all_units.iter().enumerate() {
        let pts = Duration::from_micros((idx as u64 + 1) * 33_333);
        if let Err(err) = decoder.submit(AccessUnit {
            data: &unit.data,
            timestamp: pts,
            metadata: idx as u64,
        }) {
            assert!(
                matches!(err, cranpose_services::DecoderError::NeedsKeyframe),
                "unexpected decoder submit error: {err}"
            );
        }
    }
    let _drain_ok = decoder.drain().is_ok();

    let decoded = frames
        .latest_frame()
        .expect("decoder should decode hardware-encoded H.264 stream");
    assert_eq!(decoded.rotation(), VideoRotation::Degrees90);
    assert_eq!(decoded.display_size(), (height, width));

    assert_eq!(
        decoded.color(),
        VideoColorInfo::sdr(ColorPrimaries::Bt601, ColorRange::Full),
        "the stream names the colours of the frames that went in"
    );

    let overridden = decoded.with_rotation(VideoRotation::Degrees270);
    assert_eq!(overridden.rotation(), VideoRotation::Degrees270);
    assert_eq!(overridden.display_size(), (height, width));
}

const FPS: u32 = 30;

fn frame_time(index: u32) -> Duration {
    Duration::from_secs(1) * index / FPS
}

// A gradient that moves under a little noise, which gives an encoder work in each frame.
fn moving_picture(width: u32, height: u32, index: u32, noise: &mut u32) -> Vec<u8> {
    let mut rgba = gradient_rgba(width, height, u8::try_from(index * 7 % 256).unwrap_or(0));
    for value in &mut rgba {
        *noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *value = value.saturating_add(u8::try_from(*noise >> 28).unwrap_or(0));
    }
    rgba
}

fn kilobits_per_second(units: &[EncodedUnit], frames: std::ops::Range<u32>) -> usize {
    let span = frame_time(frames.start)..frame_time(frames.end);
    let bytes: usize = units
        .iter()
        .filter(|unit| span.contains(&unit.timestamp))
        .map(|unit| unit.data.len())
        .sum();
    bytes * 8 * FPS as usize / frames.len() / 1000
}

#[test]
fn a_live_stream_follows_its_bit_rate_and_brings_a_keyframe_on_request() {
    const REQUESTED: u32 = 20;
    const LOWERED: u32 = 45;
    const LAST: u32 = 105;
    if !VideoEncoder::is_available(VideoCodec::H264) {
        return;
    }
    let (width, height) = (640, 360);
    let mut encoder = VideoEncoder::new(
        EncoderConfig::new(VideoCodec::H264, width, height)
            .with_fps(FPS)
            .with_bitrate_bps(2_000_000)
            .with_keyframe_interval(3_000),
    )
    .expect("an available encoder opens");
    let mut noise = 1;
    let mut units = Vec::new();
    for index in 0..LAST {
        if index == REQUESTED {
            encoder.request_keyframe();
        }
        if index == LOWERED {
            encoder.set_bitrate(500_000).expect("a new bit rate");
        }
        units.extend(
            encoder
                .encode(EncodeFrame {
                    width,
                    height,
                    format: EncoderInputFormat::Rgba8,
                    data: &moving_picture(width, height, index, &mut noise),
                    timestamp: frame_time(index),
                    keyframe: KeyframeRequest::Auto,
                })
                .expect("a frame encodes"),
        );
    }

    // An encoder may add keyframes of its own, and it rounds a timestamp.
    let requested = frame_time(REQUESTED);
    let keyframes: Vec<Duration> = units
        .iter()
        .filter(|unit| unit.is_keyframe)
        .map(|unit| unit.timestamp)
        .collect();
    assert!(
        keyframes
            .iter()
            .any(|time| time.abs_diff(requested) < Duration::from_millis(2)),
        "a keyframe was requested for {requested:?}, and keyframes came at {keyframes:?}"
    );
    let full = kilobits_per_second(&units, 0..LOWERED);
    // The first second after the change belongs to the change.
    let lowered = kilobits_per_second(&units, LOWERED + FPS..LAST);
    println!(
        "{full} kbit/s, then {lowered} kbit/s in {} of {LAST} pictures, keyframes at {keyframes:?}",
        units.len()
    );
    assert!(
        (1_000..4_000).contains(&full),
        "2000 kbit/s asked, {full} kbit/s sent"
    );
    assert!(
        (200..1_000).contains(&lowered),
        "500 kbit/s asked, {lowered} kbit/s sent"
    );
}
