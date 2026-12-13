use std::rc::Rc;

use cranpose_ui_graphics::{DrawScope, DrawScopeDefault};

use super::{DrawCacheBuilder, DrawCommand, Modifier};
use crate::modifier_nodes::DrawCommandElement;

impl Modifier {
    /// Draw around content.
    ///
    /// The callback runs once when the modifier is recorded. Its last
    /// `draw_content()` call splits drawing into behind (before) and overlay
    /// (after) phases. With no `draw_content()` call, all primitives draw as
    /// overlay content.
    ///
    /// Example: `Modifier::empty().draw_with_content(|scope| { ... })`
    pub fn draw_with_content(self, f: impl Fn(&mut dyn DrawScope) + 'static) -> Self {
        let func = Rc::new(move |scope: &mut DrawScopeDefault| f(scope));
        self.push_draw_command(DrawCommand::WithContent(func))
    }

    /// Draw content behind.
    ///
    /// Example: `Modifier::empty().draw_behind(|scope| { ... })`
    pub fn draw_behind(self, f: impl Fn(&mut dyn DrawScope) + 'static) -> Self {
        let func = Rc::new(move |scope: &mut DrawScopeDefault| f(scope));
        self.push_draw_command(DrawCommand::Behind(func))
    }

    /// Draw with cache.
    ///
    /// Example: `Modifier::empty().draw_with_cache(|builder| { ... })`
    pub fn draw_with_cache(self, build: impl FnOnce(&mut DrawCacheBuilder)) -> Self {
        let mut builder = DrawCacheBuilder::default();
        build(&mut builder);
        self.push_draw_commands(builder.finish())
    }

    #[inline(never)]
    fn push_draw_command(self, command: DrawCommand) -> Self {
        let modifier = Self::with_element(DrawCommandElement::new(command));
        self.then(modifier)
    }

    #[inline(never)]
    fn push_draw_commands(self, commands: Vec<DrawCommand>) -> Self {
        let modifier = Self::with_element(DrawCommandElement::from_commands(commands));
        self.then(modifier)
    }
}
