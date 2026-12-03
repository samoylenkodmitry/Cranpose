//! Static image panels in a space: placement and lookup of the bitmap each panel shows.

use cranpose::ImageBitmap;

use super::{ImagePicture, Origin, Panel, PanelKind, Space};
use crate::Pose;

#[expect(
    clippy::multiple_inherent_impl,
    reason = "static image storage in its own file"
)]
impl Space {
    // Registers the static image `panel` of `size` dp at `pose`, in a subspace whose origin is
    // `origin`, with the bitmap `image` and how the compositor shows it. It takes no room in the
    // atlas.
    pub(crate) fn place_image(
        &self,
        panel: Panel,
        picture: ImagePicture,
        image: ImageBitmap,
        size: [f32; 2],
        origin: impl Into<Origin>,
        pose: Pose,
    ) {
        self.place_kind(panel, PanelKind::Image(picture), size, origin.into(), pose);
        let mut entries = self.inner.entries.borrow_mut();
        if let Some(entry) = entries.iter_mut().find(|entry| entry.slot.id == panel.id)
            && entry
                .image
                .as_ref()
                .is_none_or(|old| old.id() != picture.bitmap_id)
        {
            entry.image = Some(image);
        }
    }

    #[cfg_attr(
        not(any(test, headset)),
        expect(dead_code, reason = "the headset backend reads bitmaps on upload")
    )]
    // The bitmap that image panel `id` currently holds, if any.
    pub(crate) fn image(&self, id: u64) -> Option<ImageBitmap> {
        self.inner
            .entries
            .borrow()
            .iter()
            .find(|entry| entry.slot.id == id)
            .and_then(|entry| entry.image.clone())
    }
}
