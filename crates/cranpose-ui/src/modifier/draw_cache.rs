use cranpose_ui_graphics::DrawScope;

use super::{DrawCacheBuilder, Modifier};
use crate::{
    draw_block::{CapturingBlock, ClosureBlock, DrawBlock},
    modifier_nodes::{DrawCommandElement, DrawPhase},
};

impl Modifier {
    /// Draw around content.
    ///
    /// The callback runs once when the modifier is recorded. Its last
    /// `draw_content()` call splits drawing into behind (before) and overlay
    /// (after) phases. With no `draw_content()` call, all primitives draw as
    /// overlay content.
    ///
    /// The closure runs again on the conditions of [`Self::draw_behind`].
    ///
    /// Example: `Modifier::empty().draw_with_content(|scope| { ... })`
    pub fn draw_with_content(self, f: impl Fn(&mut dyn DrawScope) + 'static) -> Self {
        self.push_draw(DrawPhase::WithContent, ClosureBlock(f))
    }

    // `draw_with_content` as `#[composable]` calls it: with the values that
    // the closure captured.
    #[doc(hidden)]
    pub fn __draw_with_content_captured<K: PartialEq + 'static>(
        self,
        captures: K,
        draw: impl Fn(&mut dyn DrawScope) + 'static,
    ) -> Self {
        self.push_draw(DrawPhase::WithContent, CapturingBlock { captures, draw })
    }

    /// Draw content behind.
    ///
    /// The closure runs again when a state that it read changes. A
    /// recomposition makes the closure again. It runs then if it captured
    /// another value than before, or a value that is not `Copy` and
    /// `PartialEq`. A value in a thread local or a static has no observer: a
    /// closure that reads one, and captures nothing that changed, does not
    /// run again. Read such a value in the composable and capture it.
    ///
    /// Example: `Modifier::empty().draw_behind(|scope| { ... })`
    pub fn draw_behind(self, f: impl Fn(&mut dyn DrawScope) + 'static) -> Self {
        self.push_draw(DrawPhase::Behind, ClosureBlock(f))
    }

    // `draw_behind` as `#[composable]` calls it: with the values that the
    // closure captured.
    #[doc(hidden)]
    pub fn __draw_behind_captured<K: PartialEq + 'static>(
        self,
        captures: K,
        draw: impl Fn(&mut dyn DrawScope) + 'static,
    ) -> Self {
        self.push_draw(DrawPhase::Behind, CapturingBlock { captures, draw })
    }

    /// Draw with cache.
    ///
    /// Example: `Modifier::empty().draw_with_cache(|builder| { ... })`
    pub fn draw_with_cache(self, build: impl FnOnce(&mut DrawCacheBuilder)) -> Self {
        let mut builder = DrawCacheBuilder::default();
        build(&mut builder);
        self.push_draw_element(DrawCommandElement::from_commands(builder.finish()))
    }

    fn push_draw(self, phase: DrawPhase, block: impl DrawBlock) -> Self {
        self.push_draw_element(DrawCommandElement::new(phase, block))
    }

    #[inline(never)]
    fn push_draw_element(self, element: DrawCommandElement) -> Self {
        self.then(Self::with_element(element))
    }
}
