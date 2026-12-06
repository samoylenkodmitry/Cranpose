use super::{Region, crop_png};

// The portal pictures the whole desktop; a display at an offset keeps its own
// part, and a region past the picture's edge stops at the edge.
#[test]
fn a_portal_picture_is_cut_to_the_display() {
    let folder = crate::test_scratch_dir("portal-crop");
    let whole = folder.join("whole.png");
    let (width, height) = (4u32, 2u32);
    let rgb: Vec<u8> = (0..width * height)
        .flat_map(|index| [index as u8, 0, 0])
        .collect();
    let file = std::fs::File::create(&whole).expect("a file");
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("a header");
    writer.write_image_data(&rgb).expect("the pixels");
    writer.finish().expect("the end");
    let region = Region {
        x: 2,
        y: 1,
        width: 5,
        height: 5,
    };
    let shot = crop_png(&whole, region, folder.join("shot.png")).expect("the cut");
    let decoder = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(&shot).expect("the shot"),
    ));
    let mut reader = decoder.read_info().expect("its header");
    let mut pixels = vec![0; reader.output_buffer_size().expect("a size")];
    let frame = reader.next_frame(&mut pixels).expect("its pixels");
    assert_eq!((frame.width, frame.height), (2, 1));
    assert_eq!(&pixels[..8], [6, 0, 0, 255, 7, 0, 0, 255]);
    std::fs::remove_dir_all(&folder).expect("the folder goes");
}
