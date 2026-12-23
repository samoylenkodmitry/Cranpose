//! The chevron of the iOS controls: two round strokes that meet in a tip.

use cranpose_ui::Point;
use cranpose_ui_graphics::{Brush, Color, DrawScope, Stroke, StrokeCap, StrokeJoin};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ChevronTip {
    Left,
    Right,
}

// The size of the ink and the width of its strokes, in points.
#[derive(Clone, Copy)]
pub(super) struct Chevron {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) stroke: f32,
    pub(super) tip: ChevronTip,
}

impl Chevron {
    pub(super) fn draw(self, scope: &mut dyn DrawScope, center: Point, color: Color) {
        let reach = (self.width - self.stroke) * 0.5;
        let reach = match self.tip {
            ChevronTip::Left => -reach,
            ChevronTip::Right => reach,
        };
        let rise = (self.height - self.stroke) * 0.5;
        let stroke = Stroke::new(self.stroke)
            .with_cap(StrokeCap::Round)
            .with_join(StrokeJoin::Round);
        let tip = Point::new(center.x + reach, center.y);
        for end in [center.y - rise, center.y + rise] {
            let end = Point::new(center.x - reach, end);
            scope.draw_line(Brush::solid(color), end, tip, stroke);
        }
    }
}
