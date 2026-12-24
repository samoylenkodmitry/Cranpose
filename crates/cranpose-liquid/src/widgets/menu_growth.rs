// A context menu opens out of the middle of what it belongs to and shrinks
// back into it, its rows with it. A menu of a button morphs instead.

use cranpose_animation::{
    AnimationSpec, AnimationType, Lerp, animate_float_as_state_with_initial, spring,
};
use cranpose_core::{State, derivedStateOf};
use cranpose_macros::composable;
use cranpose_ui::Modifier;
use cranpose_ui_graphics::{GraphicsLayer, Point, Rect, TransformOrigin};

use super::menu_morph::MenuMotion;

// Native's menu is 0.4 of its size when it is 0.18 of the way, 0.6 at 0.46,
// 0.83 at 0.78 and 0.96 at 0.94.
const SMALLEST: f32 = 0.27;
const STIFFNESS: f32 = 850.0;

// A menu that morphs out of its button.
pub(super) const MORPH_STIFFNESS: f32 = 62.0;
pub(super) const REVEAL_STIFFNESS: f32 = 26.0;

// How the card of a menu opens.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum MenuGrowth {
    // Its glass morphs out of a button.
    Morph,
    // It grows as a whole and draws the end of the morph all along.
    Whole,
}

// Where the opening or the closing of a menu stands.
#[derive(Clone, Copy)]
pub(super) struct MenuPhase {
    growth: MenuGrowth,
    pub(super) motion: MenuMotion,
    pub(super) appear: f32,
    pub(super) reveal: f32,
    pub(super) grow: State<f32>,
    // The menu closed to nothing.
    pub(super) gone: bool,
}

#[composable(no_skip)]
pub(super) fn rememberMenuPhase(motion: MenuMotion, growth: MenuGrowth) -> MenuPhase {
    let (expanded, whole) = (motion == MenuMotion::Opening, growth == MenuGrowth::Whole);
    let target = f32::from(expanded);
    let grow = animate_float_as_state_with_initial(
        0.0,
        target,
        if whole {
            spring(1.0, STIFFNESS)
        } else if expanded {
            spring(0.78, MORPH_STIFFNESS)
        } else {
            AnimationType::Tween(AnimationSpec::linear(205))
        },
        "menu-grow",
    );
    let reveal = animate_float_as_state_with_initial(
        0.0,
        target,
        spring(1.0, if expanded { REVEAL_STIFFNESS } else { 900.0 }),
        "menu-reveal",
    );
    let (appear, reveal) = if whole {
        (1.0, 1.0)
    } else {
        (grow.get().max(0.0), reveal.get().clamp(0.0, 1.0))
    };
    MenuPhase {
        growth,
        motion: if whole { MenuMotion::Opening } else { motion },
        appear,
        reveal,
        grow,
        gone: !expanded && derivedStateOf(move || grow.get() < 0.02).get(),
    }
}

impl MenuPhase {
    // Draws the menu that will fill `node` at the size and strength that it has
    // now, scaled about the middle of `anchor`. A menu that morphs does so in its
    // glass.
    pub(super) fn growth(self, anchor: Rect, node: Rect) -> Modifier {
        match self.growth {
            MenuGrowth::Morph => Modifier::empty(),
            MenuGrowth::Whole => grown(self.grow, anchor, node),
        }
    }
}

fn grown(progress: State<f32>, anchor: Rect, node: Rect) -> Modifier {
    let middle = Point::new(
        anchor.x + anchor.width * 0.5 - node.x,
        anchor.y + anchor.height * 0.5 - node.y,
    );
    let transform_origin = TransformOrigin {
        pivot_fraction_x: middle.x / node.width.max(1.0),
        pivot_fraction_y: middle.y / node.height.max(1.0),
    };
    Modifier::empty().graphics_layer(move || {
        let progress = progress.get().clamp(0.0, 1.0);
        let size = SMALLEST.lerp(&1.0, progress);
        GraphicsLayer {
            alpha: progress,
            scale_x: size,
            scale_y: size,
            transform_origin,
            ..GraphicsLayer::default()
        }
    })
}
