use cranpose_core::collections::bounded_lru::BoundedLruCache;
use cranpose_ui_graphics::ImageBitmap;

use super::text_glyph_cache::TEXT_GLYPH_RUN_IDLE_FRAMES;

const MAX_TEXT_IMAGE_CACHE_ITEMS: usize = 1024;

// The bytes from which on an image leaves once `TEXT_GLYPH_RUN_IDLE_FRAMES`
// frames drew without it: the images of nearly one screen of 1080 by 2400
// pixels. A list that scrolls leaves several screens of them behind each
// second.
const MAX_IDLE_TEXT_IMAGE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct TextImageCacheKey(pub(super) u64);

struct KeptImage {
    image: ImageBitmap,
    last_frame: u64,
}

// The images of the texts that the glyph atlas does not draw: animated and
// stroked ones, and those in the colors of a font.
pub(super) struct TextImageCache {
    images: BoundedLruCache<TextImageCacheKey, KeptImage>,
    bytes: usize,
    frame: u64,
}

impl TextImageCache {
    pub(super) fn new() -> Self {
        Self {
            images: BoundedLruCache::with_capacity_at_least_one(MAX_TEXT_IMAGE_CACHE_ITEMS),
            bytes: 0,
            frame: 0,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.images.len()
    }

    pub(super) fn capacity(&self) -> usize {
        self.images.cap().get()
    }

    pub(super) fn begin_frame(&mut self) {
        self.frame += 1;
        while self.bytes > MAX_IDLE_TEXT_IMAGE_BYTES
            && self
                .images
                .peek_lru()
                .is_some_and(|(_, kept)| self.frame - kept.last_frame > TEXT_GLYPH_RUN_IDLE_FRAMES)
            && let Some((_, idle)) = self.images.pop_lru()
        {
            self.bytes -= idle.image.pixels().len();
        }
    }

    pub(super) fn get(&mut self, key: TextImageCacheKey) -> Option<&ImageBitmap> {
        let kept = self.images.get_mut(&key)?;
        kept.last_frame = self.frame;
        Some(&kept.image)
    }

    pub(super) fn put(&mut self, key: TextImageCacheKey, image: ImageBitmap) {
        self.bytes += image.pixels().len();
        let last_frame = self.frame;
        if let Some((_, left)) = self.images.push(key, KeptImage { image, last_frame }) {
            self.bytes -= left.image.pixels().len();
        }
    }
}
