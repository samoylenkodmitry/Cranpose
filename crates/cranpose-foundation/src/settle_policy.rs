use std::rc::Rc;

/// A damped spring that moves a mass of 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettleSpring {
    /// A higher value pulls toward the target faster.
    pub stiffness: f32,
    /// Below 1 the spring overshoots the target, at 1 it settles without
    /// overshoot, above 1 it settles more slowly.
    pub damping_ratio: f32,
}

impl Default for SettleSpring {
    /// The snap of an iOS large title: no overshoot, at rest after about
    /// 0.35 seconds.
    fn default() -> Self {
        Self {
            stiffness: 300.0,
            damping_ratio: 1.0,
        }
    }
}

/// Where a scroll comes to rest once the user lets go of it, and the spring
/// that moves it there. `UIScrollView` has `targetContentOffset` for this,
/// Compose a snapping `FlingBehavior`. A pager rests on its pages, a large
/// title rests either open or closed.
#[derive(Clone)]
pub struct SettlePolicy {
    rest: Rc<dyn Fn(f32, f32) -> f32>,
    spring: SettleSpring,
}

impl SettlePolicy {
    /// A policy that rests a scroll at `rest(proposed, velocity)`. `proposed`
    /// is the offset at which the release would stop: the end of its fling, or
    /// the present offset of a slow release. `velocity` is the speed of the
    /// release in offset units a second. A lazy list counts its offsets from
    /// the start of its first visible item.
    pub fn new(rest: impl Fn(f32, f32) -> f32 + 'static) -> Self {
        Self {
            rest: Rc::new(rest),
            spring: SettleSpring::default(),
        }
    }

    /// The same places of rest, reached by `spring`.
    pub fn with_spring(self, spring: SettleSpring) -> Self {
        Self { spring, ..self }
    }

    /// The offset at which a release that would stop at `proposed` comes to
    /// rest.
    pub fn rest(&self, proposed: f32, velocity: f32) -> f32 {
        (self.rest)(proposed, velocity)
    }

    /// The spring that moves the scroll to its place of rest.
    pub fn spring(&self) -> SettleSpring {
        self.spring
    }
}
