use cranpose_ui_graphics::{
    DrawPrimitive, DrawScope as _, DrawScopeDefault, ShadowPrimitive, float::is_finite_positive,
};

use super::{
    Brush, Color, LayerShape, Modifier, Point, Rect, Shadow, ShadowScope, Size, inspector_metadata,
};
use crate::{
    draw_block::{DrawBlock, captures_nothing, same_value},
    modifier_nodes::{DrawCommandElement, DrawPhase},
};

impl Modifier {
    /// Draws a drop shadow behind the current content.
    ///
    /// This mirrors Compose 1.9's `dropShadow(shape) { ... }`.
    /// A recomposition runs the closure again unless it captures nothing. A
    /// change of a state that it read always does.
    pub fn drop_shadow(
        self,
        shape: LayerShape,
        block: impl Fn(&mut ShadowScope) + 'static,
    ) -> Self {
        self.push_shadow(ShadowEdge::Drop, shape, ShadowClosure(block))
    }

    /// Static shadow configuration variant mirroring Compose's `dropShadow(shape, shadow)`.
    pub fn drop_shadow_value(self, shape: LayerShape, shadow: Shadow) -> Self {
        self.push_shadow(ShadowEdge::Drop, shape, shadow)
    }

    /// Draws an inner shadow on top of current content.
    ///
    /// This mirrors Compose 1.9's `innerShadow(shape) { ... }`.
    /// A recomposition runs the closure again unless it captures nothing. A
    /// change of a state that it read always does.
    pub fn inner_shadow(
        self,
        shape: LayerShape,
        block: impl Fn(&mut ShadowScope) + 'static,
    ) -> Self {
        self.push_shadow(ShadowEdge::Inner, shape, ShadowClosure(block))
    }

    /// Static shadow configuration variant mirroring Compose's `innerShadow(shape, shadow)`.
    pub fn inner_shadow_value(self, shape: LayerShape, shadow: Shadow) -> Self {
        self.push_shadow(ShadowEdge::Inner, shape, shadow)
    }

    fn push_shadow<S: ShadowSource>(self, edge: ShadowEdge, shape: LayerShape, source: S) -> Self {
        let (phase, name) = match edge {
            ShadowEdge::Drop => (DrawPhase::Behind, "dropShadow"),
            ShadowEdge::Inner => (DrawPhase::Overlay, "innerShadow"),
        };
        let block = ShadowBlock {
            edge,
            shape,
            source,
        };
        let modifier = Self::with_element(DrawCommandElement::new(phase, block))
            .with_inspector_metadata(inspector_metadata(name, move |info| {
                info.add_property("shape", format!("{shape:?}"));
                info.add_property("shadowKind", S::KIND);
            }));
        self.then(modifier)
    }
}

// Which side of the shape's outline a shadow falls on.
#[derive(Clone, Copy, PartialEq)]
enum ShadowEdge {
    Drop,
    Inner,
}

// Where a shadow takes its configuration from. Equal sources give the same
// one.
trait ShadowSource: PartialEq + 'static {
    const KIND: &'static str;

    fn configure(&self) -> ShadowScope;
}

impl ShadowSource for Shadow {
    const KIND: &'static str = "static";

    fn configure(&self) -> ShadowScope {
        self.to_scope()
    }
}

struct ShadowClosure<F>(F);

impl<F> PartialEq for ShadowClosure<F> {
    fn eq(&self, _: &Self) -> bool {
        captures_nothing::<F>()
    }
}

impl<F: Fn(&mut ShadowScope) + 'static> ShadowSource for ShadowClosure<F> {
    const KIND: &'static str = "block";

    fn configure(&self) -> ShadowScope {
        let mut shadow = ShadowScope::default();
        (self.0)(&mut shadow);
        shadow
    }
}

#[derive(PartialEq)]
struct ShadowBlock<S> {
    edge: ShadowEdge,
    shape: LayerShape,
    source: S,
}

impl<S: ShadowSource> DrawBlock for ShadowBlock<S> {
    fn record(&self, scope: &mut DrawScopeDefault) {
        let shadow = self.source.configure();
        let build = match self.edge {
            ShadowEdge::Drop => build_drop_shadow_primitive,
            ShadowEdge::Inner => build_inner_shadow_primitive,
        };
        scope.push_recorded(build(scope.size(), self.shape, &shadow));
    }

    fn same_as(&self, other: &dyn DrawBlock) -> bool {
        same_value(self, other)
    }
}

fn normalized_scope(scope: &ShadowScope) -> Option<ShadowScope> {
    if !is_finite_positive(scope.alpha) {
        return None;
    }
    let radius = if scope.radius.is_finite() {
        scope.radius.max(0.0)
    } else {
        0.0
    };
    let spread = if scope.spread.is_finite() {
        scope.spread
    } else {
        0.0
    };
    let offset = Point {
        x: if scope.offset.x.is_finite() {
            scope.offset.x
        } else {
            0.0
        },
        y: if scope.offset.y.is_finite() {
            scope.offset.y
        } else {
            0.0
        },
    };
    Some(ShadowScope {
        radius,
        spread,
        offset,
        color: scope.color,
        brush: scope.brush.clone(),
        alpha: scope.alpha.clamp(0.0, 1.0),
        blend_mode: scope.blend_mode,
        cutout: scope.cutout,
    })
}

fn build_drop_shadow_primitive(
    size: Size,
    shape: LayerShape,
    scope: &ShadowScope,
) -> Option<DrawPrimitive> {
    let scope = normalized_scope(scope)?;
    if size.width <= 0.0 || size.height <= 0.0 {
        return None;
    }

    let brush = alpha_modulated_brush(
        scope.brush.unwrap_or_else(|| Brush::solid(scope.color)),
        scope.alpha,
    );

    let spread = scope.spread;
    let rect = Rect {
        x: scope.offset.x - spread,
        y: scope.offset.y - spread,
        width: size.width + spread * 2.0,
        height: size.height + spread * 2.0,
    };
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }

    let shape_prim = primitive_for_shape(shape, rect, brush)?;

    let cutout = if scope.cutout {
        let element_rect = Rect {
            x: 0.0,
            y: 0.0,
            width: size.width,
            height: size.height,
        };
        primitive_for_shape(shape, element_rect, Brush::solid(Color::BLACK)).map(Box::new)
    } else {
        None
    };

    Some(DrawPrimitive::Shadow(ShadowPrimitive::Drop {
        shape: Box::new(shape_prim),
        cutout,
        blur_radius: scope.radius,
        blend_mode: scope.blend_mode,
    }))
}

fn build_inner_shadow_primitive(
    size: Size,
    shape: LayerShape,
    scope: &ShadowScope,
) -> Option<DrawPrimitive> {
    let scope = normalized_scope(scope)?;
    if size.width <= 0.0 || size.height <= 0.0 {
        return None;
    }
    if scope.radius <= f32::EPSILON
        && scope.spread.abs() <= f32::EPSILON
        && scope.offset.x.abs() <= f32::EPSILON
        && scope.offset.y.abs() <= f32::EPSILON
    {
        return None;
    }

    let brush = alpha_modulated_brush(
        scope.brush.unwrap_or_else(|| Brush::solid(scope.color)),
        scope.alpha,
    );

    let outer = Rect {
        x: 0.0,
        y: 0.0,
        width: size.width,
        height: size.height,
    };
    let left = scope.offset.x + scope.spread;
    let top = scope.offset.y + scope.spread;
    let right = (scope.offset.x + size.width - scope.spread).max(left);
    let bottom = (scope.offset.y + size.height - scope.spread).max(top);
    let inner = Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    };
    if inner.width <= 0.0 || inner.height <= 0.0 {
        return None;
    }

    let fill = primitive_for_shape(shape, outer, brush)?;
    let cutout = primitive_for_shape(shape, inner, Brush::solid(Color::WHITE))?;

    Some(DrawPrimitive::Shadow(ShadowPrimitive::Inner {
        fill: Box::new(fill),
        cutout: Box::new(cutout),
        blur_radius: scope.radius,
        blend_mode: scope.blend_mode,
        clip_rect: outer,
    }))
}

fn primitive_for_shape(shape: LayerShape, rect: Rect, brush: Brush) -> Option<DrawPrimitive> {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }

    let brush = brush.over(rect);
    Some(match shape {
        LayerShape::Rectangle => DrawPrimitive::Rect {
            rect,
            brush,
            stroke: None,
        },
        LayerShape::Rounded(shape) => {
            let radii = shape.resolve(rect.width, rect.height);
            DrawPrimitive::RoundRect {
                rect,
                brush,
                radii,
                stroke: None,
            }
        }
    })
}

fn alpha_modulated_brush(brush: Brush, alpha: f32) -> Brush {
    let alpha = alpha.clamp(0.0, 1.0);
    brush.map_colors(|color| color.with_alpha(color.a() * alpha))
}
