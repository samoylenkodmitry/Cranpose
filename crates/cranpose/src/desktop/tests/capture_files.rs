use super::write_bgrx_png;

// X servers and GDI give blue, green, red and an unused byte; the PNG holds
// the same colours, opaque.
#[test]
fn blue_green_red_pixels_become_an_opaque_png() {
    let folder = crate::test_scratch_dir("capture-files");
    let shot = write_bgrx_png(
        folder.join("shot.png"),
        2,
        1,
        &[10, 20, 30, 0, 40, 50, 60, 7],
    )
    .expect("the shot");
    let decoder = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(&shot).expect("the file"),
    ));
    let mut reader = decoder.read_info().expect("its header");
    let mut pixels = vec![0; reader.output_buffer_size().expect("a size")];
    let frame = reader.next_frame(&mut pixels).expect("its pixels");
    assert_eq!((frame.width, frame.height), (2, 1));
    assert_eq!(pixels, [30, 20, 10, 255, 60, 50, 40, 255]);
    std::fs::remove_dir_all(&folder).expect("the folder goes");
}
