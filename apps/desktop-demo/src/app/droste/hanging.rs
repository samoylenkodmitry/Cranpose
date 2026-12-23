// A part of the wall that changes while the rest of the wall stays. It is a
// layer of its own, which hangs over its place on every copy, so a change
// draws this part and leaves the wall as it is.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::remember;
use cranpose_ui::{composable, space::TextureEdges, Alignment, Box, BoxSpec, Modifier, Rect, Size};

use super::{copies::Copies, frame_shadow::FrameShadow, plan::WallPlan, view::View};

const WHOLE: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 1.0,
    height: 1.0,
};

// Hangs `content`, which is laid out where it lies on the wall, over
// `place`.
#[composable(no_skip)]
pub(super) fn Hanging(
    plan: WallPlan,
    copies: Rc<Copies>,
    view: View,
    place: Rect,
    content: impl Fn() + Clone + 'static,
) {
    let patch = {
        let copies = Rc::clone(&copies);
        remember(move || {
            Rc::new(RefCell::new(
                copies.patch(place, (WHOLE, TextureEdges::Outline)),
            ))
        })
        .with(Rc::clone)
    };
    let hung = move || {
        copies.hung(
            (&mut patch.borrow_mut(), place),
            (view.level(), view.wind.get(), view.ripple.get()),
        )
    };
    Box(
        Modifier::empty()
            .size(Size::new(place.width, place.height))
            .mesh_surfaces(hung),
        BoxSpec::default(),
        move || {
            let content = content.clone();
            Box(
                Modifier::empty()
                    .wrap_content_size(Alignment::TOP_START, true)
                    .absolute_offset(-place.x, -place.y)
                    .size(plan.size),
                BoxSpec::default(),
                move || {
                    content();
                    FrameShadow(plan);
                },
            );
        },
    );
}
