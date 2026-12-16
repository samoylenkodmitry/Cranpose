// A frame's scenes: every layer's draws in lists shared by the layers of
// one nesting depth, written depth first and read by layer.

mod draw_marks;
mod frame_scenes;
mod recorder_pool;
mod room_retention;
mod scene_bank;
mod scene_view;
mod scene_writer;
#[cfg(test)]
pub(crate) mod test_layers;

pub(crate) use draw_marks::{DrawsMark, ShadowMark};
pub(crate) use frame_scenes::{FrameScenes, LayerIndex, frame_scenes_built};
pub(crate) use room_retention::{RoomRetention, room};
pub(crate) use scene_bank::{DrawIndex, SceneBank};
pub(crate) use scene_view::SceneView;
pub(crate) use scene_writer::SceneWriter;
