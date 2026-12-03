//! The surfaces of the surface panels: a surface swapchain for each owning panel, which the
//! compositor shows as quad or cylinder layers for the owner and any borrowed views.
//!
//! A decoder or a camera writes into the surface from its own thread. The compositor reads the
//! pictures with no copy, so a surface and its views cost the frame loop nothing but their layers.

use cranpose::ExternalSurface;
use openxr as xr;

use crate::{
    METERS_PER_DP,
    openxr::{
        cylinder_layers::CylinderLayer,
        frame_layers::Layer,
        graphics::Api,
        panel_layers::DENSITY,
        session::{LayerSource, QuadLayer, XrSession},
        surface_swapchain,
    },
    space::{PanelSlot, Shape, Space, SurfaceKey},
    surface_table::{SurfaceSpec, SurfaceTable},
};

struct SurfaceSwapchain {
    // Declared before `swapchain` so the native window handle releases before `xrDestroySwapchain`.
    surface: ExternalSurface,
    swapchain: xr::Swapchain<Api>,
}

pub(crate) struct SurfaceLayers {
    table: SurfaceTable<SurfaceSwapchain>,
}

impl SurfaceLayers {
    pub(crate) fn new() -> Self {
        Self {
            table: SurfaceTable::new(),
        }
    }

    // Makes the swapchain of each new owning surface panel and gives the panel its surface. Updates
    // declared swapchain dimensions in place when a producer reports its buffer size. Drops the
    // swapchain of an owning panel that left. Borrowed views never create or own swapchains.
    pub(crate) fn sync(&mut self, xr_session: &XrSession, space: &Space, panels: &[PanelSlot]) {
        let spec = SurfaceSpec {
            density: DENSITY,
            max_size: xr_session.max_swapchain_size(),
        };
        self.table.sync(
            panels,
            spec,
            |panel_id, size| match surface_swapchain::create(&xr_session.session, size) {
                Ok((swapchain, surface)) => {
                    log::info!(
                        "cranpose xr: surface swapchain for panel {panel_id} declared at {}x{}",
                        size.0,
                        size.1,
                    );
                    let key = SurfaceKey::of(&surface);
                    space.publish_surface(panel_id, surface.clone());
                    Some((SurfaceSwapchain { surface, swapchain }, key))
                }
                Err(error) => {
                    log::error!("cranpose xr: no surface for panel {panel_id}: {error}");
                    None
                }
            },
            |entry, size| match surface_swapchain::update_dimensions(
                &xr_session.session,
                &entry.swapchain,
                size,
            ) {
                Ok(true) => {
                    log::info!(
                        "cranpose xr: surface swapchain declared size updated to {}x{}",
                        size.0,
                        size.1,
                    );
                    true
                }
                Ok(false) => false,
                Err(error) => {
                    log::warn!(
                        "cranpose xr: surface swapchain update to {}x{} failed: {error}",
                        size.0,
                        size.1,
                    );
                    false
                }
            },
            |entry| entry.surface.buffer_size(),
        );
    }

    // The layers of a surface panel or borrowed view: one layer for a mono surface and one for
    // each eye of a stereo surface, as a quad or cylinder matching the slot's shape. Another kind
    // of panel or a view whose owner left has none.
    pub(crate) fn layers<'a>(
        &'a self,
        slot: &'a PanelSlot,
    ) -> impl Iterator<Item = Layer<'a>> + use<'a> {
        let size_m = slot.size().map(|dp| dp * METERS_PER_DP);
        self.table
            .resolve(slot)
            .into_iter()
            .flat_map(move |(entry, size, picture)| {
                picture
                    .stereo_mode
                    .views(size, picture.source_rect)
                    .map(move |view| {
                        let source = LayerSource::Surface(view, picture);
                        match slot.shape {
                            Shape::Flat => Layer::Quad(QuadLayer {
                                swapchain: &entry.swapchain,
                                source,
                                pose: slot.pose,
                                size: size_m,
                                space: None,
                            }),
                            Shape::Curved { radius } => Layer::Cylinder(CylinderLayer {
                                swapchain: &entry.swapchain,
                                source,
                                pose: slot.pose,
                                radius,
                                size: size_m,
                                space: None,
                            }),
                        }
                    })
            })
    }
}
