// The words that tell a person how to fall in. Their slab hangs over the bare
// one of the wall until the first push, so the wall stays as it is when they
// go.

use std::rc::Rc;

use cranpose_ui::{composable, Modifier, Text};

use super::{
    copies::Copies,
    fall::Fall,
    gallery::Gallery,
    hanging::Hanging,
    lettering::{lettering, COBALT},
    plan::WallPlan,
    slab::{Slab, SlabKind},
    view::View,
};

#[composable(no_skip)]
pub(super) fn Hint(plan: WallPlan, copies: Rc<Copies>, gallery: Gallery, view: View, fall: Fall) {
    if !fall.was_pushed() {
        Hanging(plan, copies, view, plan.hint, move || {
            Slab(SlabKind::Hint, plan, gallery.clone(), move || {
                Text(
                    "Scroll to fall in",
                    Modifier::empty(),
                    lettering(0.42 * plan.hint.height, COBALT),
                );
            });
        });
    }
}
