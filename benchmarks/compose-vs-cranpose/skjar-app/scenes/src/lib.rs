// The Skjár subject's side of the native-canvas scenes and of the still wall:
// each is drawn through the sk_* procedures of ../main.odin, which draws it with
// Skjár. It began as a copy of the adapter of Skjár's own bench/cranpose.
//
// Copyright (c) 2026 Kieran Hannigan t/a over|yonder tech
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

use perf_data::*;

#[path = "../../../wall-canvas/grid.rs"]
mod grid;
#[path = "../../../native-canvas/mod.rs"]
mod scene;
use grid::{BAR, Grid, HEADER};
use scene::{Box2, Font, ImageId, Painter, Pictures, Rgb, WHITE, Workload, patchwork::tile};

unsafe extern "C" {
    safe fn sk_rect(x: f32, y: f32, w: f32, h: f32, ink: u32, alpha: u8, radius: f32);
    fn sk_upload(rgba: *const u8, y: usize, w: usize, h: usize);
    safe fn sk_image(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        src_y: usize,
        src_w: usize,
        src_h: usize,
        radius: f32,
    );
    safe fn sk_outline(x: f32, y: f32, w: f32, h: f32, radius: f32, width: f32, ink: u32);
    safe fn sk_begin_layer(slot: usize, x: f32, y: f32, w: f32, h: f32) -> bool;
    safe fn sk_end_layer(slot: usize);
    fn sk_size(s: *const u8, len: usize, em: f32, face: u8, width: f32, result: &mut [f32; 2]);
    fn sk_text(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        s: *const u8,
        len: usize,
        em: f32,
        face: u8,
        ink: u32,
        wrap: bool,
    );
    fn sk_path(points: *const [f32; 2], n: usize, ink: u32, width: f32, bottom: f32);
    safe fn sk_clip(x: f32, y: f32, w: f32, h: f32);
    safe fn sk_pop_clip();
    safe fn sk_rotate(x: f32, y: f32, degrees: f32);
    safe fn sk_pop_rotation();
}

fn ink([r, g, b]: Rgb) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

// Where a picture stands in Skjár's picture stream: its first row and its size.
struct Uploaded {
    y: usize,
    w: usize,
    h: usize,
}

struct Canvas<'a> {
    density: f32,
    pictures: &'a Pictures<Uploaded>,
}

impl Painter for Canvas<'_> {
    fn scale(&self) -> f32 {
        self.density
    }
    fn rect(&mut self, b: Box2, color: Rgb, alpha: u8, radius: f32) {
        sk_rect(b.x, b.y, b.w, b.h, ink(color), alpha, radius);
    }
    fn image(&mut self, b: Box2, id: ImageId, radius: f32) {
        let picture = self.pictures.get(id);
        sk_image(b.x, b.y, b.w, b.h, picture.y, picture.w, picture.h, radius);
    }
    fn size(&mut self, text: &str, font: Font, width: Option<f32>) -> (f32, f32) {
        let mut size = [0.; 2];
        let width = width.unwrap_or(0.);
        // SAFETY: the callee reads `len` bytes of the text. It keeps a wrapped
        // text until the call that draws it, and the scene keeps the text as long.
        unsafe {
            sk_size(
                text.as_ptr(),
                text.len(),
                font.size,
                font.face as u8,
                width,
                &mut size,
            );
        }
        size.into()
    }
    fn text(&mut self, b: Box2, text: &str, font: Font, wrap: bool) {
        // SAFETY: the callee reads `len` bytes of the text before it returns.
        unsafe {
            sk_text(
                b.x,
                b.y,
                b.w,
                b.h,
                text.as_ptr(),
                text.len(),
                font.size,
                font.face as u8,
                ink(font.color),
                wrap,
            );
        }
    }
    fn path(&mut self, points: &[(f32, f32)], color: Rgb, stroke: f32, fill_to: Option<f32>) {
        // Rust gives a tuple no C layout.
        fn draw<const N: usize>(points: &[(f32, f32)], color: Rgb, stroke: f32, bottom: f32) {
            assert_eq!(points.len(), N);
            let points: [[f32; 2]; N] = std::array::from_fn(|i| points[i].into());
            // SAFETY: the callee reads the N points before it returns.
            unsafe { sk_path(points.as_ptr(), N, ink(color), stroke, bottom) }
        }
        match fill_to {
            Some(bottom) => draw::<GAUNTLET_SPARK_POINTS>(points, color, stroke, bottom),
            None => draw::<PATCHWORK_CHART_POINTS>(points, color, stroke, f32::NEG_INFINITY),
        }
    }
    fn clipped(&mut self, b: Box2, draw: impl FnOnce(&mut Self)) {
        sk_clip(b.x, b.y, b.w, b.h);
        draw(self);
        sk_pop_clip();
    }
    fn rotated(&mut self, (x, y): (f32, f32), degrees: f32, draw: impl FnOnce(&mut Self)) {
        sk_rotate(x, y, degrees);
        draw(self);
        sk_pop_rotation();
    }
    fn cached(&mut self, slot: usize, b: Box2, draw: impl FnOnce(&mut Self)) {
        if sk_begin_layer(slot, b.x, b.y, b.w, b.h) {
            draw(self);
            sk_end_layer(slot);
        }
    }
}

pub struct Screen {
    // None on the still wall.
    work: Option<Workload>,
    frame: FrameIndex,
    pictures: Pictures<Uploaded>,
}

// The gauntlet's text scale, and the height of the other screens' tiles, 0 on
// the gauntlet: the sizes main.odin bakes its fonts at.
#[unsafe(no_mangle)]
pub extern "C" fn scene_sizes(scale: &mut f32, tile_height: &mut f32) {
    log_to_stdout();
    let load = launch();
    *scale = gauntlet_tier(load.tier).scale;
    *tile_height = match load.scenario {
        Scenario::Gauntlet => 0.,
        Scenario::Wall | Scenario::Patchwork => wall_tier(load.tier).tile_height,
    };
}

#[unsafe(no_mangle)]
pub extern "C" fn open_scene() -> Box<Screen> {
    let load = launch();
    let mut y = 0;
    let pictures = Pictures::new(load.scenario, |bitmap| {
        let (w, h) = (bitmap.w as usize, bitmap.h as usize);
        assert_eq!(bitmap.rgba.len(), w * h * 4);
        // SAFETY: the callee copies the w x h pixels before it returns.
        unsafe { sk_upload(bitmap.rgba.as_ptr(), y, w, h) }
        let uploaded = Uploaded { y, w, h };
        y += h;
        uploaded
    });
    Box::new(Screen {
        work: Workload::new(load),
        frame: FrameIndex::new(load.freeze),
        pictures,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn close_scene(screen: Box<Screen>) {
    drop(screen);
}

// The tiles, drawn once into a layer Skjár keeps, and the cursor over them.
fn draw_wall(p: &mut Canvas, area: Box2, k: u32) {
    let grid = Grid::new(wall_tier(launch().tier), area.w, area.h);
    let cell = |index| {
        let (x, y) = grid.origin(index);
        area.at(x, y, grid.tier.tile_width, grid.tier.tile_height)
    };
    p.cached(0, area, |p| {
        for index in 0..grid.tiles {
            let b = cell(index);
            tile(p, b, index, b.h, wall_fill_rgb(index), 255);
        }
    });
    let b = cell(wall_cursor(k, grid.tiles));
    let color = ink(WALL_INK_RGB);
    sk_outline(b.x, b.y, b.w, b.h, WALL_CORNER, WALL_CURSOR_WIDTH, color);
}

// Draws the next frame of the launch's screen in a window of w x h and returns
// its index.
#[unsafe(no_mangle)]
pub extern "C" fn draw_scene(screen: &mut Screen, w: f32, h: f32, density: f32) -> u32 {
    let previous = screen.frame.get();
    screen.frame.advance();
    let k = screen.frame.get();
    let mut p = Canvas {
        density,
        pictures: &screen.pictures,
    };
    let scenario = launch().scenario;
    let background = match scenario {
        Scenario::Gauntlet => GAUNTLET_BACKGROUND_RGB,
        Scenario::Wall | Scenario::Patchwork => WALL_BACKGROUND_RGB,
    };
    p.rect(Box2::new(0., 0., w, h), background, 255, 0.);
    p.rect(Box2::new(0., 0., w, HEADER), BAR, 255, 0.);
    let title = Font::bold(20., WHITE);
    let (_, line) = p.size(scenario.title(), title, None);
    let area = Box2::new(16., (HEADER - line) / 2., w - 32., line);
    p.text(area, scenario.title(), title, false);
    let mut top = HEADER;
    if scenario != Scenario::Gauntlet {
        let clock = Font::regular(WALL_CLOCK_TEXT, WALL_INK_RGB);
        let (_, line) = p.size("0", clock, None);
        let area = Box2::new(8., top + (WALL_CLOCK_HEIGHT - line) / 2., w - 16., line);
        p.text(area, &wall_clock(k), clock, false);
        top += WALL_CLOCK_HEIGHT;
    }
    let body = Box2::new(0., top, w, h - top);
    match &mut screen.work {
        Some(work) => work.draw(&mut p, body, k, k != previous),
        None => draw_wall(&mut p, body, k),
    }
    k
}
