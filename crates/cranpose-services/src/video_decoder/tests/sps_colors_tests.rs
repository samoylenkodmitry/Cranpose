use super::*;
use crate::video_decoder::{ColorPrimaries, ColorRange, VideoCodec, sps::StreamMetadata};

// Sequence parameter sets of real encoders: without usability information, from libx264 without
// colours, from a phone that names limited range, and from a TV stick that names an RGB matrix.
const WRITTEN_BY_ENCODERS: [&[u8]; 4] = [
    b"\x67\x42\xc0\x1e\xda\x02\x80\xbf\xe5\x40",
    b"\x67\x42\xc0\x3e\xda\x02\x80\xbf\xe5\x84\x00\x00\x03\x00\x04\x00\x7a\x12\x02\x3c\x20\x10\xa8",
    b"\x67\x42\x80\x1e\xda\x02\x80\xbf\xe5\x94\x82\x81\x01\x03\x68\x50\x9a\x80",
    b"\x67\x42\xc0\x29\x8d\x68\x05\x00\x5b\xa4\x20\x00\x00\x03\x00\xf0\x88\x46\xa0",
];
const PICTURE_SET: &[u8] = b"\x00\x00\x00\x01\x68\xce\x3c\x80";
const SLICE: &[u8] = b"\x00\x00\x00\x01\x65\x88\x84\x00\x10\xff";

fn keyframe(sps: &[u8]) -> Vec<u8> {
    [&b"\x00\x00\x00\x01"[..], sps, PICTURE_SET, SLICE].concat()
}

#[test]
fn every_encoders_parameter_set_names_the_colours_and_keeps_the_rest() {
    for sps in WRITTEN_BY_ENCODERS {
        let before = StreamMetadata::parse_sps(VideoCodec::H264, sps).expect("a readable SPS");
        let mut unit = keyframe(sps);
        name_h264_colors(&mut unit);

        assert!(
            unit.ends_with(&[PICTURE_SET, SLICE].concat()),
            "the other NAL units stay: {unit:02x?}"
        );
        let named = &unit[4..unit.len() - PICTURE_SET.len() - SLICE.len()];
        assert!(
            !named
                .windows(3)
                .any(|bytes| bytes[..2] == [0, 0] && bytes[2] < 3),
            "no start code inside the SPS: {named:02x?}"
        );
        let after = StreamMetadata::parse_sps(VideoCodec::H264, named).expect("a readable SPS");
        assert_eq!(after.primaries, Some(ColorPrimaries::Bt601));
        assert_eq!(after.range, Some(ColorRange::Full));
        assert_eq!(after.max_reorder_frames, before.max_reorder_frames);
        assert_eq!(after.chroma_location, before.chroma_location);

        let once = unit.clone();
        name_h264_colors(&mut unit);
        assert_eq!(unit, once, "an SPS with the colours stays as it is");
    }
}

#[test]
fn an_access_unit_without_a_readable_parameter_set_stays_as_it_is() {
    for unit in [
        Vec::new(),
        SLICE.to_vec(),
        keyframe(b"\x67"),
        keyframe(b"\x67\x42\xc0"),
    ] {
        let mut named = unit.clone();
        name_h264_colors(&mut named);
        assert_eq!(named, unit);
    }
}
