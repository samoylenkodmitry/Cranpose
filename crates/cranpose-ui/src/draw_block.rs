// What one draw modifier records, and whether another records the same.

use std::any::Any;

use cranpose_ui_graphics::{DrawScope, DrawScopeDefault};

// The drawing of one draw modifier. Each recomposition makes the modifier's
// block again. A node keeps the block that it holds, and what that block
// recorded, while the new one is the same.
pub(crate) trait DrawBlock: Any {
    fn record(&self, scope: &mut DrawScopeDefault);

    // Whether `other` records what this block records.
    fn same_as(&self, other: &dyn DrawBlock) -> bool;
}

// Whether `other` is a block of the type of `block` and equal to it.
pub(crate) fn same_value<T: DrawBlock + PartialEq>(block: &T, other: &dyn DrawBlock) -> bool {
    (other as &dyn Any).downcast_ref() == Some(block)
}

// Whether a closure of type `F` captured nothing, so its type names all that
// it does.
pub(crate) const fn captures_nothing<F>() -> bool {
    size_of::<F>() == 0 && !cfg!(feature = "hot-reload")
}

// A closure about whose captures nothing is known.
pub(crate) struct ClosureBlock<F>(pub(crate) F);

impl<F: Fn(&mut dyn DrawScope) + 'static> DrawBlock for ClosureBlock<F> {
    fn record(&self, scope: &mut DrawScopeDefault) {
        (self.0)(scope);
    }

    fn same_as(&self, other: &dyn DrawBlock) -> bool {
        captures_nothing::<F>() && (other as &dyn Any).is::<Self>()
    }
}

// A closure beside the values that it captured.
pub(crate) struct CapturingBlock<K, F> {
    pub(crate) captures: K,
    pub(crate) draw: F,
}

impl<K: PartialEq + 'static, F: Fn(&mut dyn DrawScope) + 'static> DrawBlock
    for CapturingBlock<K, F>
{
    fn record(&self, scope: &mut DrawScopeDefault) {
        (self.draw)(scope);
    }

    fn same_as(&self, other: &dyn DrawBlock) -> bool {
        (other as &dyn Any)
            .downcast_ref::<Self>()
            .is_some_and(|other| self.captures == other.captures)
    }
}
