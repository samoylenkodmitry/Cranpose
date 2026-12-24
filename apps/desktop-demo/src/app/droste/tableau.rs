// A picture painted over several tiles, which lie bare under it.

use cranpose_foundation::SemanticsSpec;
use cranpose_ui::{composable, Box, BoxSpec, Modifier, Rect, Size};

use super::{
    gallery::{Gallery, Painting},
    tile::paint,
};

#[composable(no_skip)]
pub(super) fn Tableau(rect: Rect, painting: Painting, name: &'static str, gallery: Gallery) {
    Box(
        Modifier::empty()
            .absolute_offset(rect.x, rect.y)
            .size(Size::new(rect.width, rect.height))
            .draw_behind(move |scope| {
                let whole = Rect::from_size(scope.size());
                paint(scope, &gallery, painting, whole, 0.95);
            })
            .semantics_spec(SemanticsSpec::new().content_description(name)),
        BoxSpec::default(),
        || {},
    );
}
