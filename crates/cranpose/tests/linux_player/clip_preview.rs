// The clip preview of docs/services.md with a film that is green for its first
// second and red for its second one.

use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use cranpose::{AppLauncher, PointerSource, embedded_view::EmbeddedView, uri_for_path};

use super::support::{generate_two_color_mp4, install_player, pixel_rgba, temp_test_dir};

#[path = "../../examples/clip_preview/preview.rs"]
mod preview;

const SIZE: (u32, u32) = (320, 224);
const LINE: f32 = 202.0;
const FRAME: Duration = Duration::from_millis(16);
const WAIT: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picture {
    Green,
    Red,
    Other([u8; 4]),
}

struct Preview {
    view: EmbeddedView,
    pixels: Vec<u8>,
}

impl Preview {
    fn frame(&mut self) -> Picture {
        #[expect(
            clippy::disallowed_methods,
            reason = "the frames of a screen, off the frame loop"
        )]
        thread::sleep(FRAME);
        self.view.draw(&mut self.pixels).expect("a frame");
        match pixel_rgba(&self.pixels, SIZE.0, SIZE.0 / 2, 90) {
            [0..80, 181..=255, 0..80, _] => Picture::Green,
            [181..=255, 0..80, 0..80, _] => Picture::Red,
            other => Picture::Other(other),
        }
    }

    // Shows frames until one holds `wanted`. The finger moves before each one.
    fn wait_for(&mut self, wanted: Picture, mut finger: impl FnMut(&mut Self, u32)) {
        let deadline = Instant::now() + WAIT;
        let mut shown = Picture::Other([0; 4]);
        for step in 0.. {
            finger(self, step);
            shown = self.frame();
            if shown == wanted || Instant::now() >= deadline {
                break;
            }
        }
        assert_eq!(shown, wanted, "the picture under the finger");
    }

    fn move_to(&mut self, fraction: f32) {
        let x = fraction * SIZE.0 as f32;
        self.view.shell().set_cursor(x, LINE);
    }
}

pub(super) fn a_finger_on_the_line_moves_the_picture(ffmpeg: &Path) {
    install_player();
    let dir = temp_test_dir("cranpose-linux-player", "clip-preview");
    let film = dir.join("two_color.mp4");
    generate_two_color_mp4(ffmpeg, &film);
    let uri = uri_for_path(&film);
    let view = AppLauncher::new()
        .create_embedded_view(SIZE.0, SIZE.1, 1.0, move || {
            preview::ClipPreview(uri.clone());
        })
        .expect("embedded GPU view");
    let mut preview = Preview {
        view,
        pixels: Vec::new(),
    };
    preview
        .view
        .shell()
        .set_pointer_source(PointerSource::Touch);
    preview.wait_for(Picture::Green, |_, _| {});

    // The finger never rests, so each picture comes between two seeks.
    let swing = |low: f32, step: u32| low + 0.02 * (step % 16) as f32;
    preview.move_to(0.1);
    preview
        .view
        .shell()
        .pointer_pressed_at_position(0.1 * SIZE.0 as f32, LINE);
    preview.wait_for(Picture::Red, |preview, step| {
        preview.move_to(swing(0.6, step));
    });
    preview.wait_for(Picture::Green, |preview, step| {
        preview.move_to(swing(0.1, step));
    });

    // The film turns red at 0.5.
    for (end, picture) in [(0.54, Picture::Red), (0.46, Picture::Green)] {
        for step in 0..20 {
            preview.move_to(swing(0.3, step));
            preview.frame();
        }
        preview.move_to(end);
        let x = end * SIZE.0 as f32;
        preview.view.shell().pointer_released_at_position(x, LINE);
        preview.wait_for(picture, |_, _| {});
        for _ in 0..20 {
            assert_eq!(
                preview.frame(),
                picture,
                "the picture stays where the finger left it"
            );
        }
        preview.view.shell().pointer_pressed_at_position(x, LINE);
    }
    preview
        .view
        .shell()
        .pointer_released_at_position(0.46 * SIZE.0 as f32, LINE);
    drop(preview);
    drop(fs::remove_dir_all(&dir));
}
