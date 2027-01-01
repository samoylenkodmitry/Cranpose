use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Weak,
};

use cranpose_core::CompositionLocal;

use crate::{
    appearance::GlassTintAmount,
    glass_touch::TouchedGlass,
    theme::{LiquidColors, LiquidSegmentedStyle, LiquidTypography},
};

pub(crate) struct LiquidThreadState {
    pub(crate) in_list_section: OnceCell<CompositionLocal<bool>>,
    pub(crate) colors: OnceCell<CompositionLocal<LiquidColors>>,
    pub(crate) typography: OnceCell<CompositionLocal<LiquidTypography>>,
    pub(crate) glass_tint: OnceCell<CompositionLocal<GlassTintAmount>>,
    pub(crate) segmented: OnceCell<CompositionLocal<Option<LiquidSegmentedStyle>>>,
    pub(crate) themed: OnceCell<CompositionLocal<bool>>,
    pub(crate) glass_light_return: Cell<(f32, f32)>,
    // The glass that holds the finger. A press reaches the upper glass first.
    pub(crate) touched_glass: RefCell<Weak<TouchedGlass>>,
}

impl LiquidThreadState {
    const fn new() -> Self {
        Self {
            in_list_section: OnceCell::new(),
            colors: OnceCell::new(),
            typography: OnceCell::new(),
            glass_tint: OnceCell::new(),
            segmented: OnceCell::new(),
            themed: OnceCell::new(),
            glass_light_return: Cell::new((0.0, 1.0)),
            touched_glass: RefCell::new(Weak::new()),
        }
    }
}

thread_local! {
    static STATE: LiquidThreadState = const { LiquidThreadState::new() };
}

pub(crate) fn with<R>(f: impl FnOnce(&LiquidThreadState) -> R) -> R {
    cranpose_core::with_or_fresh(&STATE, LiquidThreadState::new, f)
}
