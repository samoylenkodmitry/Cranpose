//! The layers of the frame being ended, as the raw structs that the runtime reads.
//!
//! The list keeps its capacity from frame to frame. A raw layer names its swapchain by handle, so
//! the list holds no borrow. `fill` takes the borrowed layers and ends their use when it returns.
//! The runner's plan of the layer budget chose them, so the list holds no more than the runtime
//! takes.

use std::{ffi::c_void, ptr};

use openxr as xr;

use super::{
    cylinder_layers::CylinderLayer,
    graphics::Api,
    session::{ProjectionLayer, QuadLayer, RawProjection, RowOrigin},
    tracked_spaces::LocatedSpace,
};
use crate::volume_plan::{STAGES, Stage, VolumePlan, tests_depth, writes_depth};

type Flags = xr::sys::CompositionLayerSettingsFlagsFB;

// A layer of a panel: flat or curved.
pub(crate) enum Layer<'a> {
    Quad(QuadLayer<'a>),
    Cylinder(CylinderLayer<'a>),
}

impl Layer<'_> {
    // The layer in the space of `place`, at its pose relative to that space. A layer with no place
    // stays in the room.
    pub(crate) fn in_space(mut self, place: Option<LocatedSpace>) -> Self {
        let Some(place) = place else {
            return self;
        };
        let (pose, space) = match &mut self {
            Layer::Quad(quad) => (&mut quad.pose, &mut quad.space),
            Layer::Cylinder(cylinder) => (&mut cylinder.pose, &mut cylinder.space),
        };
        *pose = place.relative(pose);
        *space = Some(place.space);
        self
    }
}

// The layers of a frame in the stages that the compositor draws, from the bottom to the top. The
// room's layer is under all of them. The order of the stages is `STAGES`.
pub(crate) struct Stages<'a, Streams, Panels, Overlay> {
    pub(crate) streams: Streams,
    // The one projection layer of the app's 3D content, if the frame has it
    pub(crate) volumes: Option<ProjectionLayer<'a>>,
    pub(crate) panels: Panels,
    pub(crate) overlay: Overlay,
}

#[derive(Clone, Copy)]
enum RawLayer {
    // The index in the frame's projection layers, which hold the structs of the layer's views, so
    // that the pointers to them are set when the frame ends.
    Projection(usize),
    Quad(xr::sys::CompositionLayerQuad),
    Cylinder(xr::sys::CompositionLayerCylinderKHR),
}

// What a layer does with the compositor's depth buffer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Depth {
    // Nothing: the layer asks for no depth test
    Ignored,
    // The layer tests against the depth that the projection layer of the volumes wrote
    Tested,
    // The layer writes its depth, which the layers over it test against
    Written,
}

#[derive(Clone, Copy)]
struct Raw {
    layer: RawLayer,
    depth: Depth,
    // The filters that the layer asks of the compositor. The layer's chain names this struct first
    // when it asks for any and the runtime takes them.
    settings: xr::sys::CompositionLayerSettingsFB,
}

impl Raw {
    fn new(layer: RawLayer, depth: Depth, flags: Flags) -> Self {
        Self {
            layer,
            depth,
            settings: xr::sys::CompositionLayerSettingsFB {
                ty: xr::sys::CompositionLayerSettingsFB::TYPE,
                next: ptr::null(),
                layer_flags: flags,
            },
        }
    }

    fn asks(&self, flags: Flags) -> bool {
        self.settings.layer_flags.intersects(flags)
    }
}

// What a frame holds, for the log that names each change once.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    // The layers that the runtime gets, the room's included
    pub(crate) layers: usize,
    // How many of them test against the depth of the projection layer
    pub(crate) tested: usize,
    // How many write their depth into the compositor's buffer
    pub(crate) written: usize,
    // How many ride in a tracked space: the head's or a controller's aim
    pub(crate) tracked: usize,
    // How many ask the compositor to super sample their images
    pub(crate) super_sampled: usize,
    // How many ask the compositor to sharpen their images
    pub(crate) sharpened: usize,
}

// The structs that the `next` pointer of a layer names, by what the layer is.
#[derive(Clone, Copy)]
pub(crate) struct Chains {
    // For a layer that the frame draws without a depth test
    pub(crate) plain: *const c_void,
    // For a layer that tests against the depth of the projection layer
    pub(crate) tested: *const c_void,
    // Whether the runtime takes a layer's settings (`XR_FB_composition_layer_settings`). A runtime
    // without the extension would reject them.
    pub(crate) layer_settings: bool,
    // For the projection layer that writes its depth into the compositor's buffer
    pub(crate) written: *const c_void,
}

pub(crate) struct FrameLayers {
    space: xr::sys::Space,
    layers: Vec<Raw>,
    projections: Vec<RawProjection>,
    headers: Vec<*const xr::sys::CompositionLayerBaseHeader>,
    // The empty layers at the end of the list, which try how many layers the runtime takes
    padding: usize,
}

impl FrameLayers {
    // An empty list of layers in `space`, which must outlive the list's use.
    pub(crate) fn new(space: xr::sys::Space) -> Self {
        Self {
            space,
            layers: Vec::new(),
            projections: Vec::new(),
            headers: Vec::new(),
            padding: 0,
        }
    }

    // Replaces the layers with those of `stages`, in the order that the compositor draws them.
    // `plan` says which stages test depth.
    pub(crate) fn fill<'a>(
        &mut self,
        stages: Stages<
            'a,
            impl Iterator<Item = ProjectionLayer<'a>>,
            impl Iterator<Item = Layer<'a>>,
            impl Iterator<Item = QuadLayer<'a>>,
        >,
        plan: Option<VolumePlan>,
    ) {
        self.clear();
        let space = self.space;
        let Stages {
            streams,
            volumes,
            panels,
            overlay,
        } = stages;
        let (mut streams, mut panels, mut overlay) = (Some(streams), Some(panels), Some(overlay));
        for stage in STAGES {
            let depth = if tests_depth(stage, plan) {
                Depth::Tested
            } else if writes_depth(stage, plan) {
                Depth::Written
            } else {
                Depth::Ignored
            };
            let quad = |quad: &QuadLayer<'_>| {
                Raw::new(RawLayer::Quad(quad.to_raw(space)), depth, quad.settings())
            };
            match stage {
                Stage::Streams => {
                    for stream in streams.take().into_iter().flatten() {
                        let settings = stream.settings();
                        self.projections.push(stream.to_raw(space));
                        let layer = RawLayer::Projection(self.projections.len() - 1);
                        self.layers.push(Raw::new(layer, depth, settings));
                    }
                }
                Stage::Volumes => {
                    if let Some(volume) = &volumes {
                        let settings = volume.settings();
                        self.projections.push(volume.to_raw(space));
                        let layer = RawLayer::Projection(self.projections.len() - 1);
                        self.layers.push(Raw::new(layer, depth, settings));
                    }
                }
                Stage::Panels => {
                    self.layers.extend(panels.take().into_iter().flatten().map(
                        |panel| match panel {
                            Layer::Quad(layer) => quad(&layer),
                            Layer::Cylinder(cylinder) => Raw::new(
                                RawLayer::Cylinder(cylinder.to_raw(space)),
                                depth,
                                cylinder.settings(),
                            ),
                        },
                    ));
                }
                Stage::Overlay => {
                    self.layers.extend(
                        overlay
                            .take()
                            .into_iter()
                            .flatten()
                            .map(|layer| quad(&layer)),
                    );
                }
            }
        }
    }

    // The number of layers in the list.
    pub(crate) fn len(&self) -> usize {
        self.layers.len()
    }

    // Logs a runtime layer-limit refusal with the submitted layer mix.
    pub(crate) fn log_refused(&self, layers: usize, bottom: usize, cap: usize) {
        let proj = self.projections.len();
        log::warn!(
            "cranpose xr: runtime refused {layers} layers (bottom {bottom}, proj {proj}); cap {cap}"
        );
    }

    // Formats an `xrEndFrame` error with the submitted layer mix.
    pub(crate) fn end_error(&self, layers: usize, bottom: usize, error: xr::sys::Result) -> String {
        let proj = self.projections.len();
        format!("OpenXR end frame ({layers} layers, bottom {bottom}, proj {proj}): {error}")
    }

    // Puts `count` copies of the empty `layer` over the others, for a frame that tries how many
    // layers the runtime takes.
    pub(crate) fn pad(&mut self, layer: &QuadLayer<'_>, count: usize) {
        let raw = Raw::new(
            RawLayer::Quad(layer.to_raw(self.space)),
            Depth::Ignored,
            Flags::EMPTY,
        );
        self.layers.extend(std::iter::repeat_n(raw, count));
        self.padding = count;
    }

    // Takes the empty layers of `pad` away again.
    pub(crate) fn unpad(&mut self) {
        self.layers
            .truncate(self.layers.len().saturating_sub(self.padding));
        self.padding = 0;
    }

    // The pointers to the layers' structs, with `bottom` first, for the call that ends the frame.
    // `chains` are the structs that flat, curved, and top-down projection layers name: the layout
    // that says their image starts with the top row and the depth test. A layer that asks the
    // compositor for its filters names its own settings before them. The pointers go stale when
    // the list changes.
    pub(crate) fn headers(
        &mut self,
        bottom: Option<&xr::CompositionLayerBase<'_, Api>>,
        chains: Chains,
    ) -> &[*const xr::sys::CompositionLayerBaseHeader] {
        self.headers.clear();
        self.headers
            .extend(bottom.map(|layer| ptr::from_ref(layer).cast()));
        for Raw {
            layer,
            depth,
            settings,
        } in &mut self.layers
        {
            let base_chain = if *depth == Depth::Tested {
                chains.tested
            } else {
                chains.plain
            };
            let attach_settings = |next: *const c_void,
                                   settings: &mut xr::sys::CompositionLayerSettingsFB|
             -> *const c_void {
                if chains.layer_settings && !settings.layer_flags.is_empty() {
                    settings.next = next;
                    ptr::from_ref(&*settings).cast()
                } else {
                    next
                }
            };
            let header = match layer {
                RawLayer::Projection(index) => {
                    let RawProjection {
                        layer,
                        views,
                        depths,
                        space_warp,
                        origin,
                    } = &mut self.projections[*index];
                    for ((view, depth), sw) in views
                        .iter_mut()
                        .zip(depths.iter_mut())
                        .zip(space_warp.iter_mut())
                    {
                        let mut next: *const c_void = ptr::null();
                        if let Some(sw) = sw.as_mut() {
                            sw.next = next;
                            next = ptr::from_ref(sw).cast();
                        }
                        if let Some(depth) = depth.as_mut() {
                            depth.next = next;
                            next = ptr::from_ref(depth).cast();
                        }
                        view.next = next;
                    }
                    layer.views = views.as_ptr();
                    let proj_next = if *depth == Depth::Written {
                        chains.written
                    } else if *origin == RowOrigin::TopDown {
                        chains.plain
                    } else {
                        ptr::null()
                    };
                    layer.next = attach_settings(proj_next, settings);
                    ptr::from_ref(&*layer).cast()
                }
                RawLayer::Quad(quad) => {
                    quad.next = attach_settings(base_chain, settings);
                    ptr::from_ref(&*quad).cast()
                }
                RawLayer::Cylinder(cylinder) => {
                    cylinder.next = attach_settings(base_chain, settings);
                    ptr::from_ref(&*cylinder).cast()
                }
            };
            self.headers.push(header);
        }
        &self.headers
    }

    // What the frame holds, when the runtime gets `layers` layers.
    pub(crate) fn counts(&self, layers: usize) -> Counts {
        let count = |wanted| self.layers.iter().filter(|raw| raw.depth == wanted).count();
        let asking = |flags| self.layers.iter().filter(|raw| raw.asks(flags)).count();
        let tracked = self
            .layers
            .iter()
            .filter(|raw| match raw.layer {
                RawLayer::Projection(_) => false,
                RawLayer::Quad(quad) => quad.space != self.space,
                RawLayer::Cylinder(cylinder) => cylinder.space != self.space,
            })
            .count();
        Counts {
            layers,
            tested: count(Depth::Tested),
            written: count(Depth::Written),
            tracked,
            super_sampled: asking(Flags::NORMAL_SUPER_SAMPLING | Flags::QUALITY_SUPER_SAMPLING),
            sharpened: asking(Flags::NORMAL_SHARPENING | Flags::QUALITY_SHARPENING),
        }
    }

    // Empties the list. The raw layers name swapchains. The pointers name the list's own
    // structs. None of them outlives the frame.
    pub(crate) fn clear(&mut self) {
        self.headers.clear();
        self.layers.clear();
        self.projections.clear();
        self.padding = 0;
    }
}
