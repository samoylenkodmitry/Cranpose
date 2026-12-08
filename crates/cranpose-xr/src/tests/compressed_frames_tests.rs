use crate::{CompressedFrame, CompressedFrames};

#[test]
fn odd_stereo_dimensions_pad_to_eac_block_boundaries() {
    // 2496x1306: width is 8-aligned, height is odd mod 4 (1306 -> 1308 Y, 653 -> 656 UV).
    assert_eq!(CompressedFrame::y_tex_size(2496, 1306), (2496, 1308));
    assert_eq!(CompressedFrame::uv_tex_size(2496, 1306), (1248, 656));
    assert_eq!(
        CompressedFrame::y_byte_len(2496, 1306),
        (2496 / 4) * (1308 / 4) * 8
    );
    assert_eq!(
        CompressedFrame::uv_byte_len(2496, 1306),
        (1248 / 4) * (656 / 4) * 16
    );
    assert_eq!(CompressedFrame::band_rows(1306), 32);
    assert_eq!(CompressedFrame::band_count(1306), 41);
    assert_eq!(CompressedFrame::all_bands(1306), (1_u64 << 41) - 1);
}

#[test]
fn tall_frames_fit_inside_64_dirty_bands_aligned_to_eight_rows() {
    for height in [2048, 2049, 3000, 4096] {
        let rows = CompressedFrame::band_rows(height);
        assert_eq!(
            rows % 8,
            0,
            "band height {rows} must align to UV block rows"
        );
        let count = CompressedFrame::band_count(height);
        assert!(count <= 64, "height {height} produced {count} bands");
        assert!(count * rows >= height);
    }
}

#[test]
fn overflow_eviction_merges_dirty_bands_and_recycles_slots() {
    let queue = CompressedFrames::new();
    for i in 0..6_u64 {
        let mut frame = queue.acquire(16, 128);
        frame.set_metadata(i);
        frame.set_dirty_bands(1_u64 << (i % 4));
        queue.push(frame);
    }
    // Queue holds 4 newest (metadata 2, 3, 4, 5); evicted 0 (bit 0) and 1 (bit 1) merge into 2 (bit 2).
    let first = queue.next_frame().expect("first surviving frame");
    assert_eq!(first.metadata(), 2);
    assert_eq!(first.dirty_bands(), 0b0111);
    let reused_slot = first.slot();
    queue.recycle(first);

    let second = queue.next_frame().expect("second surviving frame");
    assert_eq!(second.metadata(), 3);
    assert_eq!(second.dirty_bands(), 0b1000);

    // Recycled buffer comes back with the exact same slot index and matching size.
    let reacquired = queue.acquire(16, 128);
    assert_eq!(reacquired.slot(), reused_slot);
    assert_eq!(reacquired.size(), (16, 128));
}

#[test]
fn resize_after_eviction_forces_all_bands_dirty() {
    let queue = CompressedFrames::new();
    for i in 0..5_u64 {
        let mut frame = queue.acquire(16, 64);
        frame.set_metadata(i);
        frame.set_dirty_bands(1);
        queue.push(frame);
    }
    queue.clear();
    let mut bigger = queue.acquire(32, 128);
    bigger.set_dirty_bands(1);
    queue.push(bigger);
    let out = queue.next_frame().expect("resized frame");
    assert_eq!(out.dirty_bands(), CompressedFrame::all_bands(128));
}
