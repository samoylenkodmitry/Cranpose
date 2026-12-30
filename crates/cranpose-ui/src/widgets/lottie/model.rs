use cranpose_ui_graphics::{Color, PathFillRule, StrokeCap, StrokeJoin};

#[derive(Clone, Debug)]
pub(super) struct LottieDocument {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) frame_rate: f32,
    pub(super) in_point: f32,
    pub(super) out_point: f32,
    pub(super) layers: Vec<Layer>,
    pub(super) precomps: Vec<PrecompAsset>,
}

#[derive(Clone, Debug)]
pub(super) struct PrecompAsset {
    pub(super) id: String,
    pub(super) layers: Vec<Layer>,
}

#[derive(Clone, Debug)]
pub(super) struct Layer {
    pub(super) index: Option<i64>,
    pub(super) parent: Option<i64>,
    pub(super) in_point: f32,
    pub(super) out_point: f32,
    pub(super) hidden: bool,
    pub(super) transform: Transform,
    pub(super) kind: LayerKind,
}

#[derive(Clone, Debug)]
pub(super) enum LayerKind {
    Precomp {
        ref_id: String,
        start_time: f32,
        stretch: f32,
        time_remap: Option<AnimScalar>,
    },
    Solid {
        color: Color,
        width: f32,
        height: f32,
    },
    Null,
    Shape {
        items: Vec<ShapeItem>,
    },
}

#[derive(Clone, Debug)]
pub(super) struct Transform {
    pub(super) anchor: AnimVec2,
    pub(super) position: AnimPosition,
    pub(super) scale: AnimVec2,
    pub(super) rotation: AnimScalar,
    pub(super) opacity: AnimScalar,
    pub(super) skew: AnimScalar,
    pub(super) skew_axis: AnimScalar,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            anchor: AnimValue::Static([0.0, 0.0]),
            position: AnimPosition::Combined(AnimValue::Static([0.0, 0.0])),
            scale: AnimValue::Static([100.0, 100.0]),
            rotation: AnimValue::Static(0.0),
            opacity: AnimValue::Static(100.0),
            skew: AnimValue::Static(0.0),
            skew_axis: AnimValue::Static(0.0),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum AnimPosition {
    Combined(AnimVec2),
    Split { x: AnimScalar, y: AnimScalar },
}

#[derive(Clone, Debug)]
pub(super) struct Keyframe<T> {
    pub(super) time: f32,
    pub(super) start: T,
    pub(super) end: Option<T>,
    pub(super) out_tangent: [f32; 2],
    pub(super) in_tangent: [f32; 2],
    pub(super) hold: bool,
    pub(super) spatial_out: Option<[f32; 2]>,
    pub(super) spatial_in: Option<[f32; 2]>,
}

#[derive(Clone, Debug)]
pub(super) enum AnimValue<T> {
    Static(T),
    Animated(Vec<Keyframe<T>>),
}

pub(super) type AnimScalar = AnimValue<f32>;
pub(super) type AnimVec2 = AnimValue<[f32; 2]>;
pub(super) type AnimColor = AnimValue<[f32; 4]>;
pub(super) type AnimPath = AnimValue<BezierPath>;
pub(super) type AnimFloats = AnimValue<Vec<f32>>;

#[derive(Clone, Debug, Default)]
pub(super) struct BezierPath {
    pub(super) vertices: Vec<[f32; 2]>,
    pub(super) in_tangents: Vec<[f32; 2]>,
    pub(super) out_tangents: Vec<[f32; 2]>,
    pub(super) closed: bool,
}

#[derive(Clone, Debug)]
pub(super) struct GradientData {
    pub(super) radial: bool,
    pub(super) start: AnimVec2,
    pub(super) end: AnimVec2,
    pub(super) color_count: usize,
    pub(super) stops: AnimFloats,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DashKind {
    Dash,
    Gap,
    Offset,
}

#[derive(Clone, Debug)]
pub(super) struct StrokeDash {
    pub(super) kind: DashKind,
    pub(super) value: AnimScalar,
}

#[derive(Clone, Debug)]
pub(super) struct StrokeStyle {
    pub(super) width: AnimScalar,
    pub(super) cap: StrokeCap,
    pub(super) join: StrokeJoin,
    pub(super) dashes: Vec<StrokeDash>,
}

#[derive(Clone, Debug)]
pub(super) enum ShapeItem {
    Group {
        items: Vec<Self>,
        hidden: bool,
    },
    Path {
        shape: AnimPath,
        hidden: bool,
    },
    Rect {
        position: AnimVec2,
        size: AnimVec2,
        radius: AnimScalar,
        hidden: bool,
    },
    Ellipse {
        position: AnimVec2,
        size: AnimVec2,
        hidden: bool,
    },
    Polystar {
        is_star: bool,
        points: AnimScalar,
        position: AnimVec2,
        rotation: AnimScalar,
        outer_radius: AnimScalar,
        inner_radius: AnimScalar,
        hidden: bool,
    },
    Fill {
        color: AnimColor,
        opacity: AnimScalar,
        fill_rule: PathFillRule,
        hidden: bool,
    },
    GradientFill {
        gradient: GradientData,
        opacity: AnimScalar,
        fill_rule: PathFillRule,
        hidden: bool,
    },
    Stroke {
        color: AnimColor,
        opacity: AnimScalar,
        style: StrokeStyle,
        hidden: bool,
    },
    GradientStroke {
        gradient: GradientData,
        opacity: AnimScalar,
        style: StrokeStyle,
        hidden: bool,
    },
    Trim {
        start: AnimScalar,
        end: AnimScalar,
        offset: AnimScalar,
        simultaneous: bool,
        hidden: bool,
    },
    Repeater {
        copies: AnimScalar,
        offset: AnimScalar,
        transform: Transform,
        start_opacity: AnimScalar,
        end_opacity: AnimScalar,
        hidden: bool,
    },
    Transform(Transform),
}
