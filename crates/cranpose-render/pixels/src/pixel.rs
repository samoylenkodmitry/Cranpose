//! The pixel formats the renderer draws into: straight-alpha RGBA bytes, and
//! the 16-bit pixels of small displays, which it draws without a second pass
//! over a frame of bytes.

use cranpose_render_common::{
    graph_scene::RenderDiagnostics,
    rgb565::{GlyphPixel, Rgb565, Rgb565Be, Rgb565Le},
    text_canvas::TextPixelRows,
};
use cranpose_ui_graphics::BlendMode;

use crate::{
    backdrop::BackdropDraw,
    draw::{Target, UNIT, opaque_bytes, unit_byte},
};

// How a format takes a gradient's colors.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GradientColors {
    // Dithered as Skia dithers a gradient to bytes, so that a gradient lands
    // on the bytes the Compose gradient it stands in for does.
    Dithered,
    // Undithered, for a format whose steps are coarser than that dither,
    // which they would cut away.
    Plain,
}

// Puts over each pixel of `pixels` what `blend`, one paint, leaves over it.
// The paint leaves one pixel over each pixel it meets, and a fill mostly meets
// runs of one pixel: the rest of a run takes what the paint left over its
// first.
fn blend_runs<P: Pixel>(mut pixels: &mut [P], mut blend: impl FnMut(&mut P)) {
    while let Some((first, rest)) = pixels.split_first_mut() {
        let under = *first;
        blend(first);
        let alike = P::replace_run(rest, under, *first);
        pixels = rest.get_mut(alike..).unwrap_or_default();
    }
}

// Puts `over` on each of the first `cells` that hold `under` and returns how
// many they are.
fn replace_run<T: Copy + PartialEq>(cells: &mut [T], under: T, over: T) -> usize {
    let mut alike = 0;
    for cell in cells {
        if *cell != under {
            break;
        }
        *cell = over;
        alike += 1;
    }
    alike
}

// As `replace_run`, and past the first pixels two 16-bit ones at a time. It may
// end one pixel before the run does.
#[inline]
fn replace_run_565(pixels: &mut [u16], under: u16, over: u16) -> usize {
    let (near, far) = pixels.split_at_mut(pixels.len().min(WORTH_WORDS));
    let alike = replace_run(near, under, over);
    if alike == near.len() && !far.is_empty() {
        alike + replace_long_run_565(far, under, over)
    } else {
        alike
    }
}

#[inline(never)]
fn replace_long_run_565(pixels: &mut [u16], under: u16, over: u16) -> usize {
    let (head, words, tail) = bytemuck::pod_align_to_mut::<u16, u32>(pixels);
    let first = replace_run(head, under, over);
    if first < head.len() {
        return first;
    }
    let pair = |pixel: u16| u32::from(pixel) * 0x0001_0001;
    let alike = replace_run(words, pair(under), pair(over));
    let last = if alike == words.len() {
        replace_run(tail, under, over)
    } else {
        0
    };
    first + 2 * alike + last
}

pub(crate) trait Pixel: GlyphPixel + bytemuck::Pod + PartialEq {
    const GRADIENT: GradientColors;

    // A color worked out once to blend over many pixels of the format.
    type Paint: Copy;

    // The pixel an opaque color of `bytes` gives.
    fn opaque(bytes: [u8; 4]) -> Self;

    // `color`, straight-alpha unit values, to blend under `blend_mode`.
    fn paint(
        color: [f32; 4],
        blend_mode: BlendMode,
        diagnostics: &RenderDiagnostics,
    ) -> Self::Paint;

    // `paint` where it covers `coverage` of each pixel.
    fn covering(paint: Self::Paint, coverage: f32) -> Self::Paint;

    // `paint` over the pixel, of which it covers `coverage`.
    fn blend_paint(&mut self, paint: &Self::Paint, coverage: f32);

    // `share` parts of 255 of the pixel and the rest of `other`.
    fn mix(self, other: Self, share: u8) -> Self;

    // `paint` over every pixel of `pixels`, which it covers whole. A `table`
    // keeps what the paint left over the bytes it met before; every call with
    // the same table takes the same paint.
    fn blend_run(pixels: &mut [Self], paint: Self::Paint, table: Option<&mut BlendTable>);

    // Puts `over` on the first pixels of `pixels`, which hold `under`, and
    // returns how many took it: all of the run but one pixel at most.
    fn replace_run(pixels: &mut [Self], under: Self, over: Self) -> usize;

    // Paints every pixel of `pixels` with `value`.
    fn fill(pixels: &mut [Self], value: Self);

    // Copies one row of opaque RGBA8 pixels straight into `pixels`.
    fn copy_opaque_rgba_row(pixels: &mut [Self], src: &[[u8; 4]]);

    // Paints `pixels` with the four pixels of `pattern` over and over from
    // the first.
    fn fill_pattern(pixels: &mut [Self], pattern: [Self; 4]);

    // The pixels as a text paints over them.
    fn text_rows(pixels: &mut [Self]) -> TextPixelRows<'_>;

    // Blurs the already-rendered pixels behind `draw` within its clipped shape.
    fn blur_backdrop(_target: &mut Target<'_, Self>, _draw: &BackdropDraw) {}
}

impl Pixel for [u8; 4] {
    const GRADIENT: GradientColors = GradientColors::Dithered;

    type Paint = BytePaint;

    fn opaque(bytes: [u8; 4]) -> Self {
        bytes
    }

    fn paint(
        color: [f32; 4],
        blend_mode: BlendMode,
        diagnostics: &RenderDiagnostics,
    ) -> Self::Paint {
        BytePaint::of(color, blend_mode, diagnostics)
    }

    fn covering(paint: Self::Paint, coverage: f32) -> Self::Paint {
        paint.covering(coverage)
    }

    fn blend_paint(&mut self, paint: &Self::Paint, coverage: f32) {
        paint.blend(self, coverage);
    }

    fn mix(self, other: Self, share: u8) -> Self {
        let share = u32::from(share);
        std::array::from_fn(|channel| {
            let sum = u32::from(self[channel]) * share + u32::from(other[channel]) * (255 - share);
            ((sum + 127) / 255).to_le_bytes()[0]
        })
    }

    // Out of line: inline, the table grew the loop of a fill's rows past
    // where the compiler inlines the arrays of each row's paints.
    #[inline(never)]
    fn blend_run(pixels: &mut [Self], paint: Self::Paint, table: Option<&mut BlendTable>) {
        match table {
            Some(table) => blend_runs(pixels, |pixel| table.blend(pixel, &paint)),
            None => blend_runs(pixels, |pixel| paint.blend(pixel, 1.0)),
        }
    }

    fn replace_run(pixels: &mut [Self], under: Self, over: Self) -> usize {
        replace_run(pixels, under, over)
    }

    // As whole 32-bit words where the pixels are aligned for them, a store a
    // pixel instead of four.
    fn fill(pixels: &mut [Self], value: Self) {
        match bytemuck::try_cast_slice_mut::<[u8; 4], u32>(pixels) {
            Ok(words) => fill_words(words, u32::from_ne_bytes(value)),
            Err(_) => pixels.fill(value),
        }
    }

    fn copy_opaque_rgba_row(pixels: &mut [Self], src: &[[u8; 4]]) {
        pixels.copy_from_slice(src);
    }

    fn fill_pattern(pixels: &mut [Self], pattern: [Self; 4]) {
        match bytemuck::try_cast_slice_mut::<[u8; 4], u32>(pixels) {
            Ok(words) => repeat(words, pattern.map(u32::from_ne_bytes)),
            Err(_) => repeat(pixels, pattern),
        }
    }

    fn text_rows(pixels: &mut [Self]) -> TextPixelRows<'_> {
        TextPixelRows::Rgba(pixels)
    }

    fn blur_backdrop(target: &mut Target<'_, Self>, draw: &BackdropDraw) {
        crate::draw::blur::blur_backdrop(target, draw);
    }
}

// A color to blend over RGBA8 pixels: its unit values, the alpha it lands with
// and the alpha by which it hides a pixel. The blend mode sets the two alphas
// once for each color, so no pixel asks for the mode.
#[derive(Clone, Copy)]
pub(crate) struct BytePaint {
    color: [f32; 3],
    lands: f32,
    hides: f32,
}

impl BytePaint {
    // `color`, straight-alpha unit values, to blend under `blend_mode`.
    pub(crate) fn of(
        [red, green, blue, alpha]: [f32; 4],
        blend_mode: BlendMode,
        diagnostics: &RenderDiagnostics,
    ) -> Self {
        let (lands, hides) = match blend_mode {
            BlendMode::SrcOver => (alpha, alpha),
            BlendMode::Src => (alpha, 1.0),
            BlendMode::DstOut => (0.0, alpha),
            BlendMode::Plus => (alpha, 0.0),
            _ => {
                warn_of_unknown_mode(diagnostics);
                (alpha, alpha)
            }
        };
        Self {
            color: [red, green, blue].map(|channel| channel.clamp(0.0, 1.0)),
            lands,
            hides,
        }
    }

    fn covering(self, coverage: f32) -> Self {
        Self {
            lands: self.lands * coverage,
            hides: self.hides * coverage,
            ..self
        }
    }

    // The color over `pixel`, of which it covers `coverage`.
    pub(crate) fn blend(&self, pixel: &mut [u8; 4], coverage: f32) {
        let hides = (self.hides * coverage).clamp(0.0, 1.0);
        let lands = (self.lands * coverage).clamp(0.0, 1.0);
        if hides <= 0.0 && lands <= 0.0 {
            return;
        }
        let [red, green, blue] = self.color;
        // An opaque source over anything is the source: the same bytes the
        // blend below works out, without reading the destination.
        if lands >= 1.0 && hides >= 1.0 {
            *pixel = opaque_bytes([red, green, blue, 1.0]);
            return;
        }
        let keep = 1.0 - hides;
        let under = pixel.map(|channel| UNIT[usize::from(channel)] * keep);
        *pixel = [
            unit_byte(red * lands + under[0]),
            unit_byte(green * lands + under[1]),
            unit_byte(blue * lands + under[2]),
            unit_byte(lands + under[3]),
        ];
    }
}

// Out of line: a paint is worked out in many loops, and this text in none.
#[cold]
#[inline(never)]
fn warn_of_unknown_mode(diagnostics: &RenderDiagnostics) {
    if diagnostics.claim_warning_once("pixels.unsupported-blend-mode") {
        log::warn!(
            "Pixels renderer currently supports BlendMode::SrcOver, BlendMode::Src, BlendMode::DstOut and BlendMode::Plus; falling back to SrcOver for unsupported modes"
        );
    }
}

// A color to blend over 16-bit pixels, which blend as their bytes would and
// then keep their high bits.
#[derive(Clone, Copy)]
pub(crate) enum Paint565 {
    // Source over, the blend of nearly every drawing: the color's bytes,
    // which blend in whole numbers as a glyph's do, and its alpha.
    Over { bytes: [u8; 3], alpha: f32 },
    // Any other mode blends the unit values as the bytes' blend does.
    Unit(BytePaint),
}

fn paint_565(color: [f32; 4], blend_mode: BlendMode, diagnostics: &RenderDiagnostics) -> Paint565 {
    match blend_mode {
        BlendMode::SrcOver => Paint565::Over {
            bytes: [
                unit_byte(color[0]),
                unit_byte(color[1]),
                unit_byte(color[2]),
            ],
            alpha: color[3],
        },
        _ => Paint565::Unit(BytePaint::of(color, blend_mode, diagnostics)),
    }
}

fn blend_paint_565<P: Rgb565 + GlyphPixel>(pixel: &mut P, paint: &Paint565, coverage: f32) {
    match *paint {
        Paint565::Over {
            bytes: [red, green, blue],
            alpha,
        } => pixel.blend_bytes([red, green, blue, unit_byte(alpha * coverage)]),
        Paint565::Unit(paint) => {
            let mut rgba = pixel.to_rgba();
            paint.blend(&mut rgba, coverage);
            *pixel = P::from_rgb(rgba);
        }
    }
}

// Finding the words of fewer 16-bit pixels costs more than the words save.
const WORTH_WORDS: usize = 16;

// Two 16-bit pixels a 32-bit store: the first pixel alone when it starts
// between words, and the last when one is left over.
fn fill_565(pixels: &mut [u16], value: u16) {
    if pixels.len() < WORTH_WORDS {
        let (quads, rest) = pixels.as_chunks_mut::<4>();
        for quad in quads {
            *quad = [value; 4];
        }
        return rest.fill(value);
    }
    fill_long_565(pixels, value);
}

#[inline(never)]
fn fill_long_565(pixels: &mut [u16], value: u16) {
    let (head, words, tail) = bytemuck::pod_align_to_mut::<u16, u32>(pixels);
    head.fill(value);
    fill_words(words, u32::from(value) * 0x0001_0001);
    tail.fill(value);
}

// The pattern of four pixels over and over from the first: two words a
// step, which the pattern's halves fill wherever the words start.
fn fill_pattern_565(pixels: &mut [u16], pattern: [u16; 4]) {
    let (head, words, tail) = bytemuck::pod_align_to_mut::<u16, u32>(pixels);
    repeat(head, pattern);
    let start = head.len();
    let after = start + 2 * words.len();
    let word =
        |first: usize| -> u32 { bytemuck::cast([pattern[first & 3], pattern[(first + 1) & 3]]) };
    let pair = [word(start), word(start + 2)];
    let (pairs, rest) = words.as_chunks_mut::<2>();
    for chunk in pairs {
        *chunk = pair;
    }
    // At most one word, at an even word of the run.
    rest.fill(pair[0]);
    for (offset, pixel) in tail.iter_mut().enumerate() {
        *pixel = pattern[(after + offset) & 3];
    }
}

// A 16-bit format: its pixels blend as their bytes would and keep their
// high bits, and a text paints into them in the format's byte order.
trait Pixel565: Rgb565 + GlyphPixel + bytemuck::Pod + PartialEq {
    fn text_rows_565(pixels: &mut [Self]) -> TextPixelRows<'_>;
}

impl Pixel565 for Rgb565Le {
    fn text_rows_565(pixels: &mut [Self]) -> TextPixelRows<'_> {
        TextPixelRows::Rgb565Le(pixels)
    }
}

impl Pixel565 for Rgb565Be {
    fn text_rows_565(pixels: &mut [Self]) -> TextPixelRows<'_> {
        TextPixelRows::Rgb565Be(pixels)
    }
}

impl<P: Pixel565> Pixel for P {
    const GRADIENT: GradientColors = GradientColors::Plain;

    type Paint = Paint565;

    fn opaque(bytes: [u8; 4]) -> Self {
        Self::from_rgb(bytes)
    }

    fn paint(
        color: [f32; 4],
        blend_mode: BlendMode,
        diagnostics: &RenderDiagnostics,
    ) -> Self::Paint {
        paint_565(color, blend_mode, diagnostics)
    }

    fn covering(paint: Self::Paint, coverage: f32) -> Self::Paint {
        match paint {
            Paint565::Over { bytes, alpha } => Paint565::Over {
                bytes,
                alpha: alpha * coverage,
            },
            Paint565::Unit(paint) => Paint565::Unit(paint.covering(coverage)),
        }
    }

    fn blend_paint(&mut self, paint: &Self::Paint, coverage: f32) {
        blend_paint_565(self, paint, coverage);
    }

    fn mix(self, other: Self, share: u8) -> Self {
        Self::from_rgb(self.to_rgba().mix(other.to_rgba(), share))
    }

    // Out of line, as the bytes' run is.
    #[inline(never)]
    fn blend_run(pixels: &mut [Self], paint: Self::Paint, table: Option<&mut BlendTable>) {
        let Paint565::Over {
            bytes: [red, green, blue],
            alpha,
        } = paint
        else {
            for pixel in pixels {
                blend_paint_565(pixel, &paint, 1.0);
            }
            return;
        };
        let src = [red, green, blue, unit_byte(alpha)];
        match table {
            Some(table) => blend_runs(pixels, |pixel| table.blend_565(pixel, src)),
            None => blend_runs(pixels, |pixel| pixel.blend_bytes(src)),
        }
    }

    fn replace_run(pixels: &mut [Self], under: Self, over: Self) -> usize {
        replace_run_565(
            bytemuck::cast_slice_mut(pixels),
            bytemuck::cast(under),
            bytemuck::cast(over),
        )
    }

    fn fill(pixels: &mut [Self], value: Self) {
        fill_565(bytemuck::cast_slice_mut(pixels), bytemuck::cast(value));
    }

    fn copy_opaque_rgba_row(pixels: &mut [Self], src: &[[u8; 4]]) {
        for (dst, &rgba) in pixels.iter_mut().zip(src) {
            *dst = Self::from_rgb(rgba);
        }
    }

    fn fill_pattern(pixels: &mut [Self], pattern: [Self; 4]) {
        fill_pattern_565(
            bytemuck::cast_slice_mut(pixels),
            pattern.map(bytemuck::cast),
        );
    }

    fn text_rows(pixels: &mut [Self]) -> TextPixelRows<'_> {
        Self::text_rows_565(pixels)
    }
}

// What one paint leaves over each byte of each channel, kept from the first
// pixel that shows the byte: `BytePaint` works each channel apart, so a
// byte under the paint gives one byte, whatever the other channels hold.
pub(crate) struct BlendTable {
    bytes: [[u8; 256]; 4],
    // Bit `byte % 64` of word `byte / 64` of a channel: whether `bytes`
    // holds what the paint leaves over that byte.
    known: [[u64; 4]; 4],
}

impl Default for BlendTable {
    fn default() -> Self {
        Self {
            bytes: [[0; 256]; 4],
            known: [[0; 4]; 4],
        }
    }
}

impl BlendTable {
    // `paint` over the whole of `pixel`, as `BytePaint::blend` puts it.
    fn blend(&mut self, pixel: &mut [u8; 4], paint: &BytePaint) {
        let under = *pixel;
        if let Some(over) = self.look_up(under) {
            *pixel = over;
            return;
        }
        paint.blend(pixel, 1.0);
        self.keep::<4>(under, *pixel);
    }

    // `src` over `pixel`, a 16-bit pixel, as `blend_bytes` puts it: over
    // the bytes its channels stand for, of which it keeps the high bits.
    fn blend_565<P: Rgb565 + GlyphPixel>(&mut self, pixel: &mut P, src: [u8; 4]) {
        let under = pixel.to_rgba();
        if let Some(over) = self.look_up_565(under) {
            *pixel = P::from_rgb(over);
            return;
        }
        pixel.blend_bytes(src);
        self.keep::<3>(under, pixel.to_rgba());
    }

    // Whether the table holds what the paint left over `byte` in `channel`.
    fn knows(&self, channel: usize, byte: u8) -> bool {
        let byte = usize::from(byte);
        self.known[channel][byte / 64] & (1 << (byte % 64)) != 0
    }

    // What the table holds over `under`, `None` while it misses a channel.
    // All four are tested before any is read, which the bytes' loop runs
    // fastest with: a test that returned at the first miss cost the paths
    // screen 3% more.
    fn look_up(&self, under: [u8; 4]) -> Option<[u8; 4]> {
        (0..4)
            .all(|channel| self.knows(channel, under[channel]))
            .then(|| [0, 1, 2, 3].map(|channel| self.bytes[channel][usize::from(under[channel])]))
    }

    // What the table holds over the three color channels of `under`, with
    // its alpha, `None` while it misses one. The 16-bit loop runs fastest
    // with a test that returns at the first miss: the test of all three
    // first cost the 16-bit paths screen 44% more.
    fn look_up_565(&self, under: [u8; 4]) -> Option<[u8; 4]> {
        let mut over = under;
        for channel in 0..3 {
            if !self.knows(channel, under[channel]) {
                return None;
            }
            over[channel] = self.bytes[channel][usize::from(under[channel])];
        }
        Some(over)
    }

    // Keeps that the paint left `over` over `under` in the first
    // `CHANNELS` channels.
    fn keep<const CHANNELS: usize>(&mut self, under: [u8; 4], over: [u8; 4]) {
        for channel in 0..CHANNELS {
            let byte = usize::from(under[channel]);
            self.bytes[channel][byte] = over[channel];
            self.known[channel][byte / 64] |= 1 << (byte % 64);
        }
    }
}

// `words.fill(word)` four words a step: a step of the plain loop stores one
// word, and its counter and branch cost more than the store.
fn fill_words(words: &mut [u32], word: u32) {
    let (quads, rest) = words.as_chunks_mut::<4>();
    for quad in quads {
        *quad = [word; 4];
    }
    rest.fill(word);
}

// Four items a step: a step of the plain loop stores one item, and its
// counter and branch cost more than the store.
fn repeat<T: Copy>(items: &mut [T], pattern: [T; 4]) {
    let (quads, rest) = items.as_chunks_mut::<4>();
    for quad in quads {
        *quad = pattern;
    }
    // At most three items: a copy of a slice calls memcpy for them.
    for (item, &value) in rest.iter_mut().zip(&pattern) {
        *item = value;
    }
}
