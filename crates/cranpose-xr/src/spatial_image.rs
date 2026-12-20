//! A static bitmap shown at its native pixel resolution on a compositor layer of its own.

use std::{cell::RefCell, rc::Rc};

use cranpose::{ImageBitmap, ImageSampling, PointerEvent, Rect, prelude::*};

use crate::{
    Sharpening, SubspaceModifier, SuperSamplingPattern,
    callback_slot::{Callback, invoke},
    space::{ImagePicture, local_space, local_subspace_origin},
    spatial_curved_row::resolve_placement,
    subspace_modifier::DEFAULT_PANEL_SIZE,
    surface_input::PointerSink,
};

#[derive(Default)]
struct CallbackSlots {
    pointer: RefCell<Option<Callback<PointerEvent>>>,
}

#[derive(Clone, Default)]
struct Callbacks(Rc<CallbackSlots>);

impl PartialEq for Callbacks {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// The scope of the content of a [`SpatialImage`], which receives pointer events.
/// Jetpack XR has no counterpart.
pub struct SpatialImageScope {
    callbacks: Callbacks,
}

impl SpatialImageScope {
    /// Sets the callback that receives the pointer events of a controller's ray or tracked hand
    /// on the image, as Compose's pointer input gives them to a composable. Positions are in dp
    /// from the image's top left corner, in the units of the modifier's size.
    pub fn on_pointer_event(&self, callback: impl FnMut(PointerEvent) + 'static) {
        *self.callbacks.0.pointer.borrow_mut() = Some(Box::new(callback));
    }
}

/// A static [`ImageBitmap`] shown at its native pixel resolution in a subspace.
/// Jetpack XR has no counterpart.
///
/// In a headset the bitmap uploads once into a static OpenXR swapchain at its own pixel size
/// (clamped only to the runtime's maximum swapchain dimensions), bypassing the panels' UI atlas.
/// The compositor samples the image directly at display resolution with the requested
/// `super_sampling_pattern` and `sharpening`, and blends semi-transparent pixels with premultiplied
/// alpha. Moving, curving or resizing the image updates the compositor layer without re-uploading
/// pixels or redrawing UI panels. When the frame exceeds the runtime's layer limit, the projection
/// layer draws lower-ranked images according to [`SubspaceModifier::layer_priority`].
///
/// Outside a headset the composable draws the bitmap in a box of its modifier's size with linear
/// filtering and delivers pointer events registered through [`SpatialImageScope::on_pointer_event`].
#[composable]
pub fn SpatialImage(
    image: ImageBitmap,
    modifier: SubspaceModifier,
    super_sampling_pattern: SuperSamplingPattern,
    sharpening: Sharpening,
    content: impl FnMut(&SpatialImageScope) + 'static,
) {
    let mut content = content;
    let size = modifier.size_or(DEFAULT_PANEL_SIZE);
    let callbacks = remember(Callbacks::default).with(Clone::clone);
    content(&SpatialImageScope {
        callbacks: callbacks.clone(),
    });
    let Some(space) = local_space().current() else {
        let mut box_mod =
            Modifier::empty()
                .size_points(size[0], size[1])
                .draw_behind(move |scope| {
                    scope.draw_image_at_sampled(
                        Rect::from_size(scope.size()),
                        image.clone(),
                        1.0,
                        None,
                        ImageSampling::Linear,
                    );
                });
        if callbacks.0.pointer.borrow().is_some() {
            box_mod = box_mod.pointer_input((), move |scope| {
                let flat_callbacks = callbacks.clone();
                async move {
                    scope
                        .await_pointer_event_scope(move |events| async move {
                            loop {
                                let event = events.await_pointer_event().await;
                                invoke(&flat_callbacks.0.pointer, event);
                            }
                        })
                        .await;
                }
            });
        }
        Box(box_mod, BoxSpec::default(), || {});
        return;
    };
    let panel = remember({
        let space = space.clone();
        move || space.new_panel()
    })
    .with(|panel| *panel);
    let origin = local_subspace_origin().current();
    let (pose, shape) = resolve_placement(origin, &modifier);
    let picture = ImagePicture {
        bitmap_id: image.id(),
        size: [image.width(), image.height()],
        opaque: image.is_opaque(),
        sampling: super_sampling_pattern,
        sharpening,
    };
    space.place_image(panel, picture, image, size, origin, pose);
    let id = panel.id;
    space.set_move_policy(id, modifier.move_policy());
    space.set_point_source(id, modifier.attached_point_source());
    space.set_resizable(id, modifier.resize());
    space.set_layer(id, shape, modifier.priority());
    space.set_pointer_reach(id, modifier.pointer_reach());
    let sink = remember({
        let callbacks = callbacks.clone();
        move || {
            let sink: PointerSink = Rc::new(move |event| invoke(&callbacks.0.pointer, event));
            sink
        }
    })
    .with(Clone::clone);
    let listens = callbacks.0.pointer.borrow().is_some();
    space.set_surface_sink(id, listens.then_some(sink));
    DisposableEffect(id, move |_| {
        DisposableEffectResult::new(move || space.remove(id))
    });
}

#[cfg(test)]
#[path = "tests/spatial_image_tests.rs"]
mod tests;
