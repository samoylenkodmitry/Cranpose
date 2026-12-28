use cranpose_ui_graphics::space::Material;

use crate::collect::MeshChild;

/// The surfaces of a scene that draw together, in the order the phases
/// draw.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ScenePhase {
    /// The surfaces of the scene's own space that are neither glass nor
    /// glow nor volumes, nor coloured by an app's shader.
    Opaque,
    /// The surfaces of the scene's own space an app's shader colours, each
    /// with its own pipeline.
    Shaded,
    /// Volumes, each drawn with its own shader.
    Volume,
    /// The surfaces in the spaces the scene's portals show, which draw
    /// inside their windows: those that are neither glass nor glow.
    Portal,
    /// Glass in the spaces the scene's portals show.
    PortalGlass,
    /// Glow in the spaces the scene's portals show.
    PortalGlow,
    /// Glass, which reads a copy of the page the opaque surfaces and the
    /// volumes left.
    Glass,
    /// Glow, added onto the page.
    Glow,
    // Glow an app's shader colours, added onto the page, each shader with
    // its own pipeline.
    ShadedGlow,
}

impl ScenePhase {
    /// The phase `mesh` draws in: its material's, in the space the scene's
    /// eye stands in or through a doorway.
    pub(super) fn of(mesh: &MeshChild) -> Self {
        let through_doorway = mesh.seen != 0;
        match (&mesh.surface.material, through_doorway) {
            (Material::Glass(_), false) => Self::Glass,
            (Material::Glass(_), true) => Self::PortalGlass,
            (Material::Glow, false) => Self::Glow,
            (Material::Glow | Material::ShadedGlow(_), true) => Self::PortalGlow,
            (Material::ShadedGlow(_), false) => Self::ShadedGlow,
            (_, true) => Self::Portal,
            (Material::Volume(_), false) => Self::Volume,
            (Material::Shaded(_), false) => Self::Shaded,
            (Material::Lit | Material::Unlit | Material::Emissive, false) => Self::Opaque,
        }
    }
}
