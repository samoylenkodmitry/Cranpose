// Layers that tests write their scenes from.

use cranpose_ui_graphics::{Brush, Color, CommandRecording, DrawPrimitive, Point, Rect, Size};

use super::{FrameScenes, LayerIndex, SceneBank, SceneView};
use crate::{
    collect::{ChildExtras, ChildLayer},
    scene::{Placement, RunDraw},
};

// A closed layer of `scenes` with a run at each z of `ops` and `children`
// as its children. Each such layer lies at the first depth: a test writes
// a child's content before the layer it is a child of.
pub(crate) fn layer_of(
    scenes: &mut FrameScenes,
    ops: &[usize],
    children: Vec<ChildLayer>,
) -> LayerIndex {
    let recording = CommandRecording::from_primitives(vec![DrawPrimitive::Rect {
        rect: Rect::from_size(Size::new(1.0, 1.0)),
        brush: Brush::solid(Color::WHITE),
        stroke: None,
    }]);
    let mut layer = scenes.open_root();
    let bank = layer.bank();
    for &z in ops {
        while bank.next_z() < z {
            bank.advance_z();
        }
        bank.push_run(RunDraw::of(
            &recording,
            None,
            recording.all_segments(),
            Placement::at(Point::default(), None, None),
        ));
    }
    for child in children {
        layer.push_child(child, ChildExtras::default());
    }
    layer.close()
}

// A frame's scenes that hold one layer.
pub(crate) struct WrittenLayer {
    scenes: FrameScenes,
    layer: LayerIndex,
}

impl WrittenLayer {
    // The layer whose draws `write` pushes.
    pub(crate) fn of(write: impl FnOnce(&mut SceneBank)) -> Self {
        let mut scenes = FrameScenes::default();
        let mut writer = scenes.open_root();
        write(writer.bank());
        let layer = writer.close();
        Self { scenes, layer }
    }

    pub(crate) fn view(&self) -> SceneView<'_> {
        self.scenes.view(self.layer)
    }
}
