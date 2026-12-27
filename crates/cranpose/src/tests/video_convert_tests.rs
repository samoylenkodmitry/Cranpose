use super::*;

#[test]
fn chroma_shift_matches_chroma_location() {
    let crop = CropRect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    let transform = VideoSampleTransform::new(crop, (1920, 1080), VideoRotation::Degrees0);
    let left = ConversionUniform::new(
        VideoColorInfo::default(),
        ChromaLocation::Left,
        (1920, 1080),
        YuvBitDepth::Bit8,
        transform,
    );
    let center = ConversionUniform::new(
        VideoColorInfo::default(),
        ChromaLocation::Center,
        (1920, 1080),
        YuvBitDepth::Bit8,
        transform,
    );
    let top_left = ConversionUniform::new(
        VideoColorInfo::default(),
        ChromaLocation::TopLeft,
        (1920, 1080),
        YuvBitDepth::Bit8,
        transform,
    );
    assert!((left.chroma_shift[0] - 0.5 / 1920.0).abs() < 1e-7);
    assert_eq!(left.chroma_shift[1], 0.0);
    assert_eq!(center.chroma_shift, [0.0; 4]);
    assert!((top_left.chroma_shift[0] - 0.5 / 1920.0).abs() < 1e-7);
    assert!((top_left.chroma_shift[1] - 0.5 / 1080.0).abs() < 1e-7);
}
