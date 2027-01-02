//! Shape draws whose pipeline has not compiled yet, drawn as triangles.
//!
//! A shape pipeline takes 30 to 150 ms to compile on a Mali-G76, and the
//! first screen of an app a device never ran needs about a dozen of them,
//! so that screen would wait about 250 ms for them. Until a draw's own
//! pipeline lands, its records are laid out on the CPU as triangles, every
//! edge feathered over a pixel for its antialiasing, and drawn through one
//! pipeline of position and colour, which the renderer builds as it starts.
//! The triangles follow what the shape stage draws: fills and strokes of
//! rects and rounded rects, lines, slices of path fills and arc bands, under
//! their placement's offset, scale, turn, clip rect and paint, with a
//! gradient taken at each vertex. A rounded clip clips as its rect.

mod builder;
mod clip;
mod laid_shapes;
mod pass_meshes;
mod pipeline;
mod placement;
mod record;
mod record_vertices;
mod rounded_ring;
mod shade;
mod slice;
mod strips;

pub(crate) use builder::MeshVertex;
pub(crate) use pass_meshes::{MeshBuffers, PassMeshes, RunMeshes};
pub(crate) use pipeline::{MESH_FALLBACK_PIPELINES, MeshBlend, mesh_pipeline_job};
pub(crate) use placement::{MeshPaint, MeshPlacement, MeshRecords, MeshTarget};
