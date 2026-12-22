//! What a background modifier draws, kept as plain data.

use cranpose_ui_graphics::{
    BlendMode, CornerRadii, DrawScope, Rect, RoundedCornerShape, ShapeRecorder, Size,
};

use crate::{
    modifier::{
        Brush, Color, CoordinatorRect, coordinator_rect::CompactCoordinatorRect,
        packed::PackedColor,
    },
    widgets::nodes::{LayoutParts, PartsHandle},
};

#[derive(Clone)]
struct GeneralBackground {
    color: Color,
    shape: Option<RoundedCornerShape>,
    coordinator: CoordinatorRect,
}

#[derive(Clone)]
enum BackgroundFill {
    // `radius` is non-NaN for uniform rounded corners and `f32::NAN` for a
    // plain rect. Keeping a single `CompactCoordinatorRect` variant lets
    // rustc reuse its tag niches across `BackgroundFill`, `DrawCommand`,
    // `PrimarySlice` and `SlicesStorage`.
    Srgb {
        color: [u8; 4],
        radius: f32,
        coordinator: CompactCoordinatorRect,
    },
    General(Box<GeneralBackground>),
}

fn uniform_radius(shape: RoundedCornerShape) -> Option<f32> {
    let radii = shape.radii();
    let bits = radii.top_left.to_bits();
    (!radii.top_left.is_nan()
        && radii.top_right.to_bits() == bits
        && radii.bottom_right.to_bits() == bits
        && radii.bottom_left.to_bits() == bits)
        .then_some(radii.top_left)
}

/// What a background modifier draws: its color over the rect of its
/// coordinator, rounded when a corner shape of the chain shapes it. It is
/// plain data, so a renderer can keep it as one shape.
#[derive(Clone)]
pub struct BackgroundDraw {
    fill: BackgroundFill,
}

const _: () = assert!(
    size_of::<BackgroundDraw>() <= 24,
    "BackgroundDraw stays at most 24 B"
);

impl BackgroundDraw {
    #[inline]
    pub(crate) fn from_srgb_placed(
        color: [u8; 4],
        radius: f32,
        parts: Option<PartsHandle>,
        ordinal: usize,
    ) -> Self {
        let coordinator = match parts {
            Some(parts) => CompactCoordinatorRect::Placed {
                parts,
                ordinal: u32::try_from(ordinal).unwrap_or(u32::MAX),
            },
            None => CompactCoordinatorRect::Node,
        };
        Self {
            fill: BackgroundFill::Srgb {
                color,
                radius,
                coordinator,
            },
        }
    }

    pub(crate) fn new(
        color: Color,
        shape: Option<RoundedCornerShape>,
        coordinator: CoordinatorRect,
    ) -> Self {
        let fill = match (PackedColor::from_color(color), shape) {
            (PackedColor::Srgb8(packed_color), None) => match coordinator.try_into_compact() {
                Ok(compact) => BackgroundFill::Srgb {
                    color: packed_color,
                    radius: f32::NAN,
                    coordinator: compact,
                },
                Err(coordinator) => BackgroundFill::General(Box::new(GeneralBackground {
                    color,
                    shape: None,
                    coordinator,
                })),
            },
            (PackedColor::Srgb8(packed_color), Some(shape))
                if let Some(radius) = uniform_radius(shape) =>
            {
                match coordinator.try_into_compact() {
                    Ok(compact) => BackgroundFill::Srgb {
                        color: packed_color,
                        radius,
                        coordinator: compact,
                    },
                    Err(coordinator) => BackgroundFill::General(Box::new(GeneralBackground {
                        color,
                        shape: Some(shape),
                        coordinator,
                    })),
                }
            }
            _ => BackgroundFill::General(Box::new(GeneralBackground {
                color,
                shape,
                coordinator,
            })),
        };
        Self { fill }
    }

    /// The color the background fills with.
    pub fn color(&self) -> Color {
        match &self.fill {
            BackgroundFill::Srgb { color, .. } => {
                Color::from_rgba_u8(color[0], color[1], color[2], color[3])
            }
            BackgroundFill::General(general) => general.color,
        }
    }

    fn shape(&self) -> Option<RoundedCornerShape> {
        match &self.fill {
            BackgroundFill::Srgb { radius, .. } => {
                (!radius.is_nan()).then(|| RoundedCornerShape::uniform(*radius))
            }
            BackgroundFill::General(general) => general.shape,
        }
    }

    /// The rect the background fills in a node of `size`, with the radii of
    /// its corners when a corner shape rounds it.
    pub fn shape_in(&self, size: Size) -> (Rect, Option<CornerRadii>) {
        self.resolve_shape(size, None)
    }

    #[inline]
    pub(crate) fn shape_in_parts(
        &self,
        size: Size,
        known: (PartsHandle, &LayoutParts),
    ) -> (Rect, Option<CornerRadii>) {
        self.resolve_shape(size, Some(known))
    }

    #[inline]
    fn resolve_shape(
        &self,
        size: Size,
        known: Option<(PartsHandle, &LayoutParts)>,
    ) -> (Rect, Option<CornerRadii>) {
        match &self.fill {
            BackgroundFill::Srgb {
                radius,
                coordinator,
                ..
            } => {
                let rect = match known {
                    Some(known) => coordinator.rect_in(size, known),
                    None => coordinator.rect(size),
                };
                let radii = (!radius.is_nan())
                    .then(|| RoundedCornerShape::uniform(*radius).resolve(rect.width, rect.height));
                (rect, radii)
            }
            BackgroundFill::General(general) => {
                let rect = match known {
                    Some(known) => general.coordinator.rect_in(size, known),
                    None => general.coordinator.rect(size),
                };
                let radii = general
                    .shape
                    .map(|shape| shape.resolve(rect.width, rect.height));
                (rect, radii)
            }
        }
    }

    /// Records the background into `scope`, whose size is the node's.
    pub fn draw(&self, scope: &mut dyn DrawScope) {
        self.fill(scope, self.color());
    }

    // Fills the background's shape with `color` in place of its own.
    pub(crate) fn fill(&self, scope: &mut dyn DrawScope, color: Color) {
        let brush = Brush::solid(color);
        match self.shape_in(scope.size()) {
            (rect, Some(radii)) => scope.draw_round_rect_at(rect, brush, radii),
            (rect, None) => scope.draw_rect_at(rect, brush),
        }
    }

    /// Records the background into `recorder` as `shape`, which
    /// [`Self::shape_in`] gives for the node's size: the shape [`Self::draw`]
    /// records into a draw scope.
    pub fn record(&self, shape: (Rect, Option<CornerRadii>), recorder: &mut ShapeRecorder) {
        let brush = Brush::solid(self.color());
        match shape {
            (rect, Some(radii)) => {
                recorder.push_round_rect(rect, &brush, radii, None, BlendMode::SrcOver);
            }
            (rect, None) => {
                recorder.push_rect(rect, &brush, None, BlendMode::SrcOver);
            }
        }
    }

    // Whether `other` draws the same in every node.
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        if self.color() != other.color() || self.shape() != other.shape() {
            return false;
        }
        match (&self.fill, &other.fill) {
            (
                BackgroundFill::Srgb { coordinator: a, .. },
                BackgroundFill::Srgb { coordinator: b, .. },
            ) => a.same_as(b),
            (BackgroundFill::General(a), BackgroundFill::General(b)) => {
                a.coordinator.same_as(&b.coordinator)
            }
            (BackgroundFill::Srgb { coordinator: a, .. }, BackgroundFill::General(b))
            | (BackgroundFill::General(b), BackgroundFill::Srgb { coordinator: a, .. }) => {
                a.same_as_full(&b.coordinator)
            }
        }
    }
}
