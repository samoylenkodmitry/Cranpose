//! The picture that meshes show, and the colours between its pixels.

use std::{fmt, sync::Arc};

use crate::{ImageBitmap, Size};

/// A picture that meshes show, in sizes each half the one before, for the
/// meshes that show it small.
#[derive(Clone)]
pub struct MeshPicture {
    // The hash of what it shows.
    hash: u64,
    // The pixels of the first image that the picture covers.
    size: Size,
    images: Arc<[ImageBitmap]>,
}

/// What a renderer gives for a layer that a mesh shows.
pub enum LayerPicture {
    /// The picture that it gave before.
    Kept(MeshPicture),
    /// What the layer draws now.
    New {
        /// The layer's pixels, and more past its right and lower edges.
        image: ImageBitmap,
        /// The hash of what it draws.
        hash: u64,
    },
}

impl PartialEq for MeshPicture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.images, &other.images)
    }
}

impl fmt::Debug for MeshPicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MeshPicture").field(self.image()).finish()
    }
}

impl MeshPicture {
    // The smallest image, in pixels: a mesh that shows less is a dot.
    const LEAST: u32 = 8;

    // `picture` of a layer that covers `size` of its pixels.
    pub(super) fn of(picture: LayerPicture, size: Size) -> Self {
        let (image, hash) = match picture {
            LayerPicture::Kept(kept) => return kept,
            LayerPicture::New { image, hash } => (image, hash),
        };
        let mut images = vec![image];
        while let Some(half) = images
            .last()
            .filter(|image| image.width().max(image.height()) > Self::LEAST)
            .and_then(halved)
        {
            images.push(half);
        }
        Self {
            hash,
            size,
            images: images.into(),
        }
    }

    /// The picture in its full size.
    pub fn image(&self) -> &ImageBitmap {
        &self.images[0]
    }

    /// Whether it shows what a layer of the hash `hash` draws in `size`.
    pub fn is(&self, hash: u64, size: Size) -> bool {
        self.hash == hash && self.size == size
    }

    // The image whose pixels are the nearest to the device's, for a triangle
    // that shows `part` of the picture in a pixel, and its part under the
    // picture.
    pub(super) fn at_density(&self, part: f32) -> Option<(Texels<'_>, [f32; 2])> {
        // What bilinear filtering reads with no pixel left out.
        const MOST: f32 = 3.0;
        let mut size = [self.size.width, self.size.height];
        let mut level = 0;
        while part * size[0] * size[1] > MOST && level + 1 < self.images.len() {
            size = size.map(|side| side * 0.5);
            level += 1;
        }
        Some((Texels::of(self.images.get(level)?)?, size))
    }
}

// `image` at half its size: each pixel is the mean of up to four.
fn halved(image: &ImageBitmap) -> Option<ImageBitmap> {
    let half = [image.width(), image.height()].map(|side| side.div_ceil(2));
    let (width, [across, down]) = (image.width() as usize, half.map(|side| side as usize));
    let texels = image.pixels().as_chunks::<4>().0;
    let mut pixels = Vec::with_capacity(across * down * 4);
    for y in 0..down {
        let upper = texels.get(2 * y * width..)?.get(..width)?;
        let lower = texels
            .get((2 * y + 1) * width..)
            .and_then(|rest| rest.get(..width))
            .unwrap_or(upper);
        for (upper, lower) in upper.chunks(2).zip(lower.chunks(2)) {
            let four = [
                upper[0],
                upper[upper.len() - 1],
                lower[0],
                lower[lower.len() - 1],
            ];
            pixels.extend_from_slice(&mean(four, [1024; 4]));
        }
    }
    ImageBitmap::from_rgba8(half[0], half[1], pixels).ok()
}

// The mean of four colours, each weighed by its alpha and by its weight, of
// 4096 for all four.
fn mean(four: [[u8; 4]; 4], weights: [u32; 4]) -> [u8; 4] {
    let covers = [0, 1, 2, 3].map(|at| u32::from(four[at][3]) * weights[at]);
    let cover: u32 = covers.iter().sum();
    if cover == 0 {
        return [0; 4];
    }
    let channel = |at: usize| {
        let sum: u32 = four
            .iter()
            .zip(covers)
            .map(|(color, cover)| u32::from(color[at]) * cover)
            .sum();
        low_byte((sum + cover / 2) / cover)
    };
    [
        channel(0),
        channel(1),
        channel(2),
        low_byte((cover + 2048) >> 12),
    ]
}

fn low_byte(value: u32) -> u8 {
    value.to_le_bytes()[0]
}

// The pixels of one image of a picture.
pub(super) struct Texels<'a> {
    pixels: &'a [[u8; 4]],
    width: usize,
    // The place of the last texel, in 16 bits past the point.
    last: [i32; 2],
    pub(super) opaque: bool,
}

impl<'a> Texels<'a> {
    fn of(image: &'a ImageBitmap) -> Option<Self> {
        let last = |side: u32| {
            i32::try_from(side.checked_sub(1)?)
                .ok()?
                .checked_mul(1 << 16)
        };
        let last = [last(image.width())?, last(image.height())?];
        let (width, height) = (image.width() as usize, image.height() as usize);
        let pixels = image.pixels().as_chunks::<4>().0;
        (pixels.len() == width * height).then(|| Self {
            pixels,
            width,
            last,
            opaque: image.is_opaque(),
        })
    }

    // The four texels around `u` and `v`, and how far the point lies from
    // the first toward the others, of 256.
    fn around(&self, [u, v]: [i32; 2]) -> ([[u8; 4]; 4], u32, u32) {
        let [last_u, last_v] = self.last;
        let (u, v) = (u.clamp(0, last_u), v.clamp(0, last_v));
        let (right, below) = (usize::from(u < last_u), usize::from(v < last_v));
        let (u, v) = (u.cast_unsigned(), v.cast_unsigned());
        let (x, row) = ((u >> 16) as usize, (v >> 16) as usize * self.width);
        let (right, below) = (x + right, row + below * self.width);
        let four = [
            self.pixels[row + x],
            self.pixels[row + right],
            self.pixels[below + x],
            self.pixels[below + right],
        ];
        (four, (u >> 8) & 0xff, (v >> 8) & 0xff)
    }

    // The colour between opaque texels.
    pub(super) fn mixed(&self, place: [i32; 2]) -> [u8; 4] {
        let (four, across, down) = self.around(place);
        let [a, b, c, d] = four.map(u32::from_le_bytes);
        lerp(lerp(a, b, across), lerp(c, d, across), down).to_le_bytes()
    }

    // The colour between texels that may be clear.
    pub(super) fn weighed(&self, place: [i32; 2]) -> [u8; 4] {
        let (four, across, down) = self.around(place);
        let (before, above) = (256 - across, 256 - down);
        let weights = [before * above, across * above, before * down, across * down];
        mean(four, weights.map(|weight| weight >> 4))
    }
}

// Mixes four bytes at once, two in each half of a word.
fn lerp(a: u32, b: u32, part: u32) -> u32 {
    const EVEN: u32 = 0x00ff_00ff;
    let mix = |a: u32, b: u32| ((a & EVEN) * (256 - part) + (b & EVEN) * part) >> 8 & EVEN;
    mix(a, b) | mix(a >> 8, b >> 8) << 8
}
