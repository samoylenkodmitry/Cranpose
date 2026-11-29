//! The surfaces of the surface panels: a surface swapchain for each owning panel, which the
//! compositor shows as quad layers for the owner and any borrowed views.
//!
//! A decoder or a camera writes into the surface from its own thread. The compositor reads the
//! pictures with no copy, so a surface and its views cost the frame loop nothing but their layers.

use openxr as xr;

use crate::{
    METERS_PER_DP,
    openxr::{
        graphics::Api,
        panel_layers::DENSITY,
        session::{LayerSource, QuadLayer, XrSession},
        surface_swapchain,
    },
    space::{PanelSlot, Space, SurfaceKey},
    surface_table::SurfaceTable,
};

pub(crate) struct SurfaceLayers {
    table: SurfaceTable<xr::Swapchain<Api>>,
}

impl SurfaceLayers {
    pub(crate) fn new() -> Self {
        Self {
            table: SurfaceTable::new(),
        }
    }

    // Makes the swapchain of each new owning surface panel and gives the panel its surface. Drops
    // the swapchain of an owning panel that left. Borrowed views never create or own swapchains.
    pub(crate) fn sync(&mut self, xr_session: &XrSession, space: &Space, panels: &[PanelSlot]) {
        self.table.sync(
            panels,
            DENSITY,
            |panel_id, size| match surface_swapchain::create(&xr_session.session, size) {
                Ok((swapchain, surface)) => {
                    let key = SurfaceKey::of(&surface);
                    space.publish_surface(panel_id, surface);
                    Some((swapchain, key))
                }
                Err(error) => {
                    log::error!("cranpose xr: no surface for panel {panel_id}: {error}");
                    None
                }
            },
        );
    }

    // The layers of a surface panel or borrowed view: one layer for a mono surface and one for
    // each eye of a stereo surface. Another kind of panel or a view whose owner left has none.
    pub(crate) fn layers<'a>(
        &'a self,
        slot: &'a PanelSlot,
    ) -> impl Iterator<Item = QuadLayer<'a>> + use<'a> {
        self.table
            .resolve(slot)
            .into_iter()
            .flat_map(move |(swapchain, size, picture)| {
                picture
                    .stereo_mode
                    .views(size, picture.source_rect)
                    .map(move |view| QuadLayer {
                        swapchain,
                        source: LayerSource::Surface(view, picture),
                        pose: slot.pose,
                        size: slot.size().map(|dp| dp * METERS_PER_DP),
                        space: None,
                    })
            })
    }
}
