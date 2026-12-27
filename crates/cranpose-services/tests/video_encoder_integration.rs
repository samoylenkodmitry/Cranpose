use std::time::Duration;

use cranpose_services::{
    AccessUnit, DecoderConfig, DecoderOutput, EncodeFrame, EncoderConfig, EncoderError,
    EncoderInputFormat, KeyframeRequest, VideoCodec, VideoDecoder, VideoEncoder, VideoRotation,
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
    let width = 320u32;
    let height = 240u32;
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

    let overridden = decoded.with_rotation(VideoRotation::Degrees270);
    assert_eq!(overridden.rotation(), VideoRotation::Degrees270);
    assert_eq!(overridden.display_size(), (height, width));
}
