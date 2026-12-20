//! A surface that a video decoder or a camera writes into, shown in a subspace.

use std::{cell::RefCell, rc::Rc};

use cranpose::{ExternalSurface, PointerEvent, prelude::*};

use crate::{
    Sharpening, StereoMode, SubspaceModifier, SuperSamplingPattern, SurfacePlacement,
    callback_slot::{Callback, invoke},
    space::{SurfaceKey, SurfaceOrigin, SurfacePicture, local_space, local_subspace_origin},
    spatial_curved_row::resolve_placement,
    subspace_modifier::DEFAULT_PANEL_SIZE,
    surface_input::PointerSink,
};

// The callbacks that the content registered. The scope's methods set them, and the surface's
// effect calls them.
#[derive(Default)]
struct CallbackSlots {
    created: RefCell<Option<Callback<ExternalSurface>>>,
    destroyed: RefCell<Option<Callback<ExternalSurface>>>,
    pointer: RefCell<Option<Callback<PointerEvent>>>,
}

#[derive(Clone, Default)]
struct Callbacks(Rc<CallbackSlots>);

impl PartialEq for Callbacks {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// The scope of the content of a [`SpatialExternalSurface`], which receives the surface.
/// Jetpack XR's `SpatialExternalSurfaceScope`.
pub struct SpatialExternalSurfaceScope {
    callbacks: Callbacks,
    placement: SurfacePlacement,
}

impl SpatialExternalSurfaceScope {
    /// Returns a handle that updates this surface's pose, size and crop in the frame loop without
    /// recomposing.
    pub fn placement(&self) -> SurfacePlacement {
        self.placement.clone()
    }

    /// Sets the callback that receives the surface once the headset has made it, on the
    /// thread of the composition. A decoder or a camera writes into the surface from any thread.
    /// Jetpack XR's `onSurfaceCreated`.
    pub fn on_surface_created(&self, callback: impl FnMut(ExternalSurface) + 'static) {
        *self.callbacks.0.created.borrow_mut() = Some(Box::new(callback));
    }

    /// Sets the callback that receives the surface when the composable leaves the composition,
    /// on the thread of the composition. The writer must stop before the callback returns. The
    /// headset ends the surface afterwards. Jetpack XR's `onSurfaceDestroyed`.
    pub fn on_surface_destroyed(&self, callback: impl FnMut(ExternalSurface) + 'static) {
        *self.callbacks.0.destroyed.borrow_mut() = Some(Box::new(callback));
    }

    /// Sets the callback that receives the pointer events of a controller's ray on the surface, as
    /// Compose's pointer input gives them to a composable. The positions are in dp from the
    /// surface's top left corner, in the units of the surface's size. A surface of `width` by
    /// `height` dp that shows a picture of `w` by `h` pixels maps a position to the picture's
    /// pixel `(x / width * w, y / height * h)`. The events are `Enter` when the ray first meets
    /// the surface, `Move` while it moves over it, `Down` when the trigger goes down and `Up`
    /// when it goes up, and `Exit` when the ray leaves. An `Up` comes also when the ray left the
    /// surface during the press, or the controller was lost, at the last place on the surface.
    /// Jetpack XR's `InteractionPolicy.onInputEvent`.
    pub fn on_pointer_event(&self, callback: impl FnMut(PointerEvent) + 'static) {
        *self.callbacks.0.pointer.borrow_mut() = Some(Box::new(callback));
    }
}

/// The scope of the content of a [`SpatialExternalSurfaceView`], which receives pointer events.
/// Jetpack XR has no counterpart.
pub struct SpatialExternalSurfaceViewScope {
    callbacks: Callbacks,
    placement: SurfacePlacement,
}

impl SpatialExternalSurfaceViewScope {
    /// Returns a handle that updates this view's pose, size and crop in the frame loop without
    /// recomposing.
    pub fn placement(&self) -> SurfacePlacement {
        self.placement.clone()
    }

    /// Sets the callback that receives the pointer events of a controller's ray on the view, in
    /// dp from the view's top left corner. See [`SpatialExternalSurfaceScope::on_pointer_event`].
    pub fn on_pointer_event(&self, callback: impl FnMut(PointerEvent) + 'static) {
        *self.callbacks.0.pointer.borrow_mut() = Some(Box::new(callback));
    }
}

/// A surface of the size that `modifier` gives, into which a video decoder or a camera writes
/// pictures. Jetpack XR's `SpatialExternalSurface`.
///
/// In a headset the compositor shows the pictures as a layer at the surface's place, and the
/// app's own composition and the GPU never copy them. The layer stands at the surface's place
/// and size, among the panels in the order of their distance from the head. The controllers'
/// rays show over it. On a runtime that tests a layer against the depth of the 3D content, a
/// controller's model or a volume in front of the surface shows in front of it. `content` receives
/// the scope that delivers the [`ExternalSurface`] through [`on_surface_created`] and
/// [`on_surface_destroyed`]. `stereo_mode` tells how the picture divides between the eyes.
/// `super_sampling_pattern` tells how the compositor samples the picture onto the display's
/// pixels (see [`SuperSamplingPattern`]). `sharpening` tells whether the compositor sharpens it
/// (see [`Sharpening`]). `source_rect` crops each eye's picture to normalized `[u0, v0, u1, v1]`
/// coordinates in `[0.0, 1.0]`, or shows the whole picture when `None`. Jetpack XR's
/// `SpatialExternalSurface` has no `super_sampling_pattern`, `sharpening` or `source_rect`
/// parameter. A controller's ray stops on the surface. Its trigger does nothing there, unless the
/// content sets [`on_pointer_event`].
///
/// The modifier's [`curved`](SubspaceModifier::curved) bends the surface onto a cylinder layer
/// when the runtime supports cylinder layers, and [`resizable`](SubspaceModifier::resizable) lets
/// the user resize the surface. The picture fills the whole surface, so a resize that does not
/// [maintain the aspect ratio](crate::ResizeLimits::maintain_aspect_ratio) stretches it. On a
/// runtime with `XR_FB_swapchain_update_state_android_surface`, reporting the producer's pixel
/// dimensions through [`ExternalSurface::set_buffer_size`] updates the swapchain's declared size
/// in place without recreating the surface; `VideoDecoder` reports its output dimensions
/// automatically.
///
/// Outside a headset the surface draws as an empty box of its size, and the callbacks never run.
///
/// [`on_surface_created`]: SpatialExternalSurfaceScope::on_surface_created
/// [`on_surface_destroyed`]: SpatialExternalSurfaceScope::on_surface_destroyed
/// [`on_pointer_event`]: SpatialExternalSurfaceScope::on_pointer_event
#[composable]
pub fn SpatialExternalSurface(
    stereo_mode: StereoMode,
    modifier: SubspaceModifier,
    super_sampling_pattern: SuperSamplingPattern,
    sharpening: Sharpening,
    source_rect: Option<[f32; 4]>,
    content: impl FnMut(&SpatialExternalSurfaceScope) + 'static,
) {
    let mut content = content;
    PlacedSurface(
        SurfacePicture {
            stereo_mode,
            sampling: super_sampling_pattern,
            sharpening,
            source_rect,
            origin: SurfaceOrigin::Own,
        },
        modifier,
        move |callbacks, placement| {
            content(&SpatialExternalSurfaceScope {
                callbacks,
                placement,
            });
        },
    );
}

/// A second view of an existing [`ExternalSurface`] at its own place, size and crop.
///
/// The view borrows the compositor swapchain of the [`SpatialExternalSurface`] that owns
/// `surface`, with no copy and no new surface. The owner controls the lifetime of the swapchain:
/// a view whose owner has left the composition draws nothing, and this view's compositor layer
/// leaves as soon as this composable leaves the composition. `source_rect` crops each eye's
/// picture to normalized `[u0, v0, u1, v1]` coordinates in `[0.0, 1.0]`, or shows the whole
/// picture when `None`. `content` receives [`SpatialExternalSurfaceViewScope`] to listen for
/// pointer events on the view. Outside a headset the view draws as an empty box of its size.
/// Jetpack XR has no counterpart.
#[composable]
pub fn SpatialExternalSurfaceView(
    surface: ExternalSurface,
    stereo_mode: StereoMode,
    modifier: SubspaceModifier,
    super_sampling_pattern: SuperSamplingPattern,
    sharpening: Sharpening,
    source_rect: Option<[f32; 4]>,
    content: impl FnMut(&SpatialExternalSurfaceViewScope) + 'static,
) {
    let key = SurfaceKey::of(&surface);
    // Keep the borrowed surface alive while this view stays composed so the native window address
    // in `key` cannot be reused for a new surface.
    DisposableEffect(key, move |_| {
        DisposableEffectResult::new(move || {
            let _held = surface;
        })
    });
    let mut content = content;
    PlacedSurface(
        SurfacePicture {
            stereo_mode,
            sampling: super_sampling_pattern,
            sharpening,
            source_rect,
            origin: SurfaceOrigin::Shared(key),
        },
        modifier,
        move |callbacks, placement| {
            content(&SpatialExternalSurfaceViewScope {
                callbacks,
                placement,
            });
        },
    );
}

#[composable]
fn PlacedSurface(
    picture: SurfacePicture,
    modifier: SubspaceModifier,
    register: impl FnOnce(Callbacks, SurfacePlacement) + 'static,
) {
    let size = modifier.size_or(DEFAULT_PANEL_SIZE);
    let Some(space) = local_space().current() else {
        Box(
            Modifier::empty().size_points(size[0], size[1]),
            BoxSpec::default(),
            || {},
        );
        return;
    };
    let panel = remember({
        let space = space.clone();
        move || space.new_panel()
    })
    .with(|panel| *panel);
    let origin = local_subspace_origin().current();
    let (pose, shape) = resolve_placement(origin, &modifier);
    space.place_surface(panel, picture, size, origin, pose);
    let id = panel.id;
    space.set_move_policy(id, modifier.move_policy());
    space.set_point_source(id, modifier.attached_point_source());
    space.set_resizable(id, modifier.resize());
    space.set_layer(id, shape, modifier.priority());
    space.set_pointer_reach(id, modifier.pointer_reach());
    let callbacks = remember(Callbacks::default).with(Clone::clone);
    register(callbacks.clone(), SurfacePlacement::new(space.clone(), id));
    // The sink is made once and stays while the content sets a pointer callback. A surface with
    // no callback takes no pointer events.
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
    if picture.origin == SurfaceOrigin::Own {
        SurfaceEvents(panel.surface, callbacks);
    }
}

// The effect reads the surface's state, so a new surface composes only this function.
#[composable]
fn SurfaceEvents(surface: MutableState<Option<ExternalSurface>>, callbacks: Callbacks) {
    let Some(surface) = surface.get() else {
        return;
    };
    DisposableEffect(surface.clone(), move |_| {
        invoke(&callbacks.0.created, surface.clone());
        DisposableEffectResult::new(move || invoke(&callbacks.0.destroyed, surface))
    });
}

#[cfg(test)]
#[path = "tests/spatial_external_surface_tests.rs"]
mod tests;
