//! In which bands the GPU paints a picture between the frames of a page.

use std::{sync::Arc, time::Duration};

use cranpose_shader_passes::{BandTime, DrawBands, DrawCosts, EstimatedDrawCosts, PageMotion};

const SHADER: u64 = 1;
const SIZE: (u32, u32) = (2000, 1000);

fn costs() -> Arc<EstimatedDrawCosts> {
    let costs = EstimatedDrawCosts::default();
    costs.note_shader(SHADER, 60_000);
    Arc::new(costs)
}

fn bands(costs: &Arc<EstimatedDrawCosts>, size: (u32, u32)) -> Box<dyn DrawBands> {
    Arc::clone(costs).bands(SHADER, size)
}

// A band that `late` frames found at work, a refresh of 16 ms apart.
fn time(late: u32) -> BandTime {
    BandTime {
        late,
        at_work: Duration::from_millis(16) * late,
        done: Duration::from_millis(16) * (late + 1),
    }
}

// The pixels of each band to the end of the picture, where each is `late`.
fn paint(bands: &mut dyn DrawBands, page: PageMotion, late: impl Fn(u64) -> u32) -> Vec<u64> {
    let mut painted = Vec::new();
    while let Some((_, _, width, height)) = bands.next(page) {
        let pixels = u64::from(width) * u64::from(height);
        painted.push(pixels);
        bands.learn(time(late(pixels)));
        assert!(painted.len() < 100_000, "the picture ends");
    }
    painted
}

#[test]
fn the_bands_cover_each_pixel_once() {
    for size in [(1, 1), (333, 97), (17, 400), (640, 33), (2, 15)] {
        let mut bands = bands(&costs(), size);
        let mut covered = vec![0u8; size.0 as usize * size.1 as usize];
        let mut turn = 0;
        while let Some((x, y, width, height)) = bands.next(PageMotion::Moves) {
            assert!(width > 0 && height > 0, "{size:?}: a band has pixels");
            for row in y..y + height {
                let start = (row * size.0 + x) as usize;
                for pixel in &mut covered[start..start + width as usize] {
                    *pixel += 1;
                }
            }
            turn += 1;
            bands.learn(time(u32::from(turn % 5 == 0)));
        }
        assert!(covered.iter().all(|&times| times == 1), "{size:?}");
    }
}

#[test]
fn the_bands_grow_to_what_the_gpu_does_in_a_frame() {
    // A GPU that shades 100,000 pixels in a frame.
    let late = |pixels: u64| u32::from(pixels > 100_000);
    for page in [PageMotion::Moves, PageMotion::Rests] {
        let costs = costs();
        let first = paint(&mut *bands(&costs, SIZE), page, late);
        assert!(first[0] < 2_000, "{page:?}: nothing is known at first");
        let late_bands = first.iter().filter(|&&pixels| late(pixels) > 0);
        assert!(late_bands.count() <= first.len() / 4, "{page:?}: {first:?}");
        assert!(first.len() < 50, "{page:?}: {first:?}");
        let second = paint(&mut *bands(&costs, SIZE), page, late);
        assert!(second[0] > 40_000, "{page:?}: the next one starts there");
    }
}

#[test]
fn a_page_that_starts_to_move_halves_the_bands() {
    let after_a_rest = |page| {
        let costs = costs();
        let mut bands = bands(&costs, SIZE);
        for _ in 0..7 {
            bands.next(PageMotion::Rests).expect("a large picture");
            bands.learn(time(0));
        }
        let (_, _, width, height) = bands.next(page).expect("a large picture");
        width * height
    };
    let rests = after_a_rest(PageMotion::Rests);
    let moves = after_a_rest(PageMotion::Moves);
    assert!(moves * 9 < rests * 5, "{rests} at rest, {moves} in motion");
}

#[test]
fn a_band_tells_the_pace_of_a_whole_draw() {
    let after = |at_work, done| {
        let costs = costs();
        let mut bands = bands(&costs, SIZE);
        bands.next(PageMotion::Moves).expect("a large picture");
        let told = bands.learn(BandTime {
            late: 1,
            at_work: Duration::from_micros(at_work),
            done: Duration::from_micros(done),
        });
        (told.is_some(), costs.submits(SHADER, SIZE))
    };
    assert_eq!(after(0, 16_000), (false, 28), "a late look proves nothing");
    let (told, submits) = after(0, 200);
    assert!(told && submits < 6, "a tenth of the time: {submits}");
    let (told, submits) = after(20_000, 36_000);
    assert!(told && submits > 200, "ten times as long: {submits}");
}
