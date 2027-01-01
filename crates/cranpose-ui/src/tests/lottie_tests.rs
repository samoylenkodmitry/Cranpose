use std::io::Write;

use cranpose_ui_graphics::{CommandRecording, DrawScope, DrawScopeDefault, Size};
use flate2::{Compression, write::GzEncoder};

use super::*;
use crate::{HeadlessRenderer, Modifier, RenderOp, run_test_composition};

const ANIMATED_STICKER_JSON: &str = r#"{
  "v": "5.7.4",
  "fr": 60,
  "ip": 0,
  "op": 60,
  "w": 100,
  "h": 100,
  "assets": [
    {
      "id": "comp_0",
      "layers": [
        {
          "ty": 4,
          "ind": 1,
          "ip": 0,
          "op": 60,
          "ks": { "o": { "a": 0, "k": 100 }, "p": { "a": 0, "k": [50, 50] }, "s": { "a": 0, "k": [100, 100] } },
          "shapes": [
            { "ty": "el", "p": { "a": 0, "k": [0, 0] }, "s": { "a": 0, "k": [40, 40] } },
            { "ty": "fl", "c": { "a": 0, "k": [0.2, 0.6, 1.0, 1.0] }, "o": { "a": 0, "k": 100 } }
          ]
        }
      ]
    }
  ],
  "layers": [
    {
      "ty": 4,
      "ind": 2,
      "parent": 3,
      "ip": 0,
      "op": 60,
      "ks": {
        "o": { "a": 0, "k": 100 },
        "p": {
          "a": 1,
          "k": [
            { "t": 0, "s": [0, 0], "o": { "x": [0.42], "y": [0] }, "i": { "x": [0.58], "y": [1] } },
            { "t": 60, "s": [20, 10] }
          ]
        },
        "s": { "a": 0, "k": [100, 100] }
      },
      "shapes": [
        {
          "ty": "gr",
          "it": [
            { "ty": "rc", "p": { "a": 0, "k": [0, 0] }, "s": { "a": 0, "k": [30, 30] }, "r": { "a": 0, "k": 6 } },
            { "ty": "tm", "s": { "a": 0, "k": 0 }, "e": { "a": 1, "k": [{ "t": 0, "s": [25] }, { "t": 60, "s": [100] }] }, "o": { "a": 0, "k": 0 } },
            {
              "ty": "gf",
              "t": 1,
              "s": { "a": 0, "k": [-15, 0] },
              "e": { "a": 0, "k": [15, 0] },
              "g": { "p": 2, "k": { "a": 0, "k": [0, 1, 0, 0, 1, 0, 0, 1] } },
              "o": { "a": 0, "k": 100 }
            },
            {
              "ty": "st",
              "c": { "a": 0, "k": [1, 1, 1, 1] },
              "o": { "a": 0, "k": 100 },
              "w": { "a": 0, "k": 3 },
              "lc": 2,
              "lj": 2
            },
            { "ty": "tr", "p": { "a": 0, "k": [0, 0] }, "s": { "a": 0, "k": [100, 100] }, "o": { "a": 0, "k": 100 } }
          ]
        }
      ]
    },
    {
      "ty": 3,
      "ind": 3,
      "ip": 0,
      "op": 60,
      "ks": { "p": { "a": 0, "k": [30, 40] }, "r": { "a": 0, "k": 15 }, "s": { "a": 0, "k": [100, 100] }, "o": { "a": 0, "k": 100 } }
    },
    {
      "ty": 0,
      "ind": 4,
      "refId": "comp_0",
      "ip": 0,
      "op": 60,
      "st": 0,
      "ks": { "p": { "a": 0, "k": [0, 0] }, "s": { "a": 0, "k": [100, 100] }, "o": { "a": 0, "k": 80 } }
    }
  ]
}"#;

fn gzip_bytes(input: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(input).expect("write gzip payload");
    encoder.finish().expect("finish gzip payload")
}

#[test]
fn decodes_plain_json_and_gzipped_tgs_with_matching_metadata() {
    let from_json = LottieComposition::from_json(ANIMATED_STICKER_JSON).expect("parse json");
    let tgs = gzip_bytes(ANIMATED_STICKER_JSON.as_bytes());
    let from_tgs = LottieComposition::from_bytes(&tgs).expect("parse tgs");

    assert_eq!(from_json.size(), Size::new(100.0, 100.0));
    assert_eq!(from_tgs.size(), Size::new(100.0, 100.0));
    assert!((from_tgs.frame_rate() - 60.0).abs() < 1e-4);
    assert!((from_tgs.duration_seconds() - 1.0).abs() < 1e-4);
}

#[test]
fn animated_progress_changes_emitted_draw_primitives() {
    let composition = LottieComposition::from_bytes(&gzip_bytes(ANIMATED_STICKER_JSON.as_bytes()))
        .expect("parse tgs");

    let mut rec_start = CommandRecording::default();
    let mut scope_start = DrawScopeDefault::new(Size::new(200.0, 200.0), &mut rec_start);
    composition.draw_at_progress(&mut scope_start, 0.0);
    let ops_start = scope_start.into_primitives();

    let mut rec_end = CommandRecording::default();
    let mut scope_end = DrawScopeDefault::new(Size::new(200.0, 200.0), &mut rec_end);
    composition.draw_at_progress(&mut scope_end, 1.0);
    let ops_end = scope_end.into_primitives();

    assert!(
        !ops_start.is_empty(),
        "start frame must emit vector primitives"
    );
    assert!(!ops_end.is_empty(), "end frame must emit vector primitives");
    assert_ne!(
        ops_start, ops_end,
        "animated position and trim must produce distinct primitives across progress"
    );
}

#[test]
fn lottie_animation_at_progress_renders_into_headless_scene() {
    let tgs = gzip_bytes(ANIMATED_STICKER_JSON.as_bytes());
    let mut composition = run_test_composition(move || {
        let lottie = rememberLottieComposition(&tgs).expect("remember lottie");
        LottieAnimationAtProgress(lottie, 0.5, Modifier::empty().size_points(128.0, 128.0));
    });

    let root = composition.root().expect("root node");
    let measurements = composition
        .measure_layout(root, Size::new(200.0, 200.0))
        .expect("measure lottie layout");
    let tree = measurements.layout_tree().expect("layout tree");
    let scene = HeadlessRenderer::new().render(&tree);
    let has_primitives = scene
        .operations()
        .iter()
        .any(|op| matches!(op, RenderOp::Primitive { .. }));
    assert!(
        has_primitives,
        "headless render scene must contain lottie primitives"
    );
}

#[test]
fn rejects_invalid_dimensions_and_corrupt_gzip() {
    let bad_dims = r#"{"fr":60,"ip":0,"op":10,"w":0,"h":100,"layers":[]}"#;
    assert_eq!(
        LottieComposition::from_json(bad_dims).expect_err("zero width"),
        LottieError::InvalidDimensions
    );

    let bad_range = r#"{"fr":60,"ip":10,"op":10,"w":100,"h":100,"layers":[]}"#;
    assert_eq!(
        LottieComposition::from_json(bad_range).expect_err("empty range"),
        LottieError::InvalidFrameRange
    );

    let corrupt_tgs = [0x1f, 0x8b, 0x08, 0x00, 0xff, 0xff];
    assert!(matches!(
        LottieComposition::from_bytes(&corrupt_tgs),
        Err(LottieError::Decompress(_))
    ));
}
