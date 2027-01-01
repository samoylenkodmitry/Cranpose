use std::ops::Deref;

use crate::{RecomposeScope, thread_state::try_runtimes};

// A layout that composes its items while it measures reads a list for itself
// and one for the item, and a layout of that kind in the item two more.
const SPARE_LISTS: usize = 4;

// The most scopes that a kept list has room for: a longer one grew in a spike.
const SPARE_LIST_CAPACITY: usize = 256;

/// The recompose scopes that the content of a subcomposition opened.
#[derive(Default)]
pub struct ComposedScopes(Vec<RecomposeScope>);

impl ComposedScopes {
    pub(super) fn push(&mut self, scope: RecomposeScope) {
        if self.0.capacity() == 0 {
            let spare = try_runtimes(|state| state.spare_composed_scopes.borrow_mut().pop());
            self.0 = spare.flatten().unwrap_or_default();
        }
        self.0.push(scope);
    }
}

impl Deref for ComposedScopes {
    type Target = [RecomposeScope];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for ComposedScopes {
    fn drop(&mut self) {
        if !(1..=SPARE_LIST_CAPACITY).contains(&self.0.capacity()) {
            return;
        }
        // Emptied before the borrow: the drop of a scope may run any code.
        self.0.clear();
        let list = std::mem::take(&mut self.0);
        try_runtimes(|state| {
            let mut spare = state.spare_composed_scopes.borrow_mut();
            if spare.len() < SPARE_LISTS {
                spare.push(list);
            }
        });
    }
}
