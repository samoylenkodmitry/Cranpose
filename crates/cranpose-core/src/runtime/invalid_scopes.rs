use std::{
    cell::{Cell, RefCell},
    rc::Weak,
};

use crate::{RecomposeScope, RecomposeScopeInner, ScopeId, scope_order::ScopeOrder};

// The scopes to recompose: how many wait, their queue, and the storage that
// one pass over them leaves for the next.
#[derive(Default)]
pub(super) struct InvalidScopes {
    count: Cell<usize>,
    queue: RefCell<Vec<Weak<RecomposeScopeInner>>>,
    spare: RefCell<Vec<RecomposeScope>>,
    // Places a pass's scopes in depth order.
    order: RefCell<ScopeOrder>,
}

impl InvalidScopes {
    // Counts one more scope to recompose, until `release` gives it back.
    pub(super) fn hold(&self) {
        self.count.set(self.count.get() + 1);
    }

    pub(super) fn release(&self) {
        self.count.set(self.count.get().saturating_sub(1));
    }

    pub(super) fn push(&self, scope: Weak<RecomposeScopeInner>) {
        self.queue.borrow_mut().push(scope);
    }

    pub(super) fn take(&self) -> Option<Vec<RecomposeScope>> {
        // An empty queue keeps its storage for the next invalidation.
        let pending = {
            let mut queue = self.queue.borrow_mut();
            if queue.is_empty() {
                return None;
            }
            std::mem::take(&mut *queue)
        };
        self.live(pending)
    }

    // The scopes of `pending` that are still to recompose, ancestors first.
    // Out of line: a composition also asks for them once after the last one,
    // when none is left.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn live(&self, mut pending: Vec<Weak<RecomposeScopeInner>>) -> Option<Vec<RecomposeScope>> {
        let mut scopes = std::mem::take(&mut *self.spare.borrow_mut());
        scopes.extend(
            pending
                .iter()
                .filter_map(RecomposeScope::upgrade)
                .filter(RecomposeScope::is_enqueued),
        );
        pending.clear();
        let mut queue = self.queue.borrow_mut();
        if queue.is_empty() {
            std::mem::swap(&mut *queue, &mut pending);
        }
        drop(queue);
        if scopes.is_empty() {
            self.recycle(scopes);
            return None;
        }
        // Ancestors first, as Compose recomposes in composition order: a
        // scope that a recomposing parent removes or composes again does not
        // run first with the arguments it had.
        // Scopes of one depth keep their queue order.
        if scopes.len() > 1 {
            let mut order = self.order.borrow_mut();
            order.order_by(&mut scopes, RecomposeScope::depth);
        }
        Some(scopes)
    }

    pub(super) fn recycle(&self, mut scopes: Vec<RecomposeScope>) {
        // Cleared before the borrow: dropping a scope may run any code.
        scopes.clear();
        let mut spare = self.spare.borrow_mut();
        if spare.capacity() < scopes.capacity() {
            *spare = scopes;
        }
    }

    pub(super) fn any(&self) -> bool {
        self.count.get() != 0
    }

    pub(super) fn len(&self) -> usize {
        self.count.get()
    }

    pub(super) fn queue_len(&self) -> usize {
        self.queue.borrow().len()
    }

    pub(super) fn queue_capacity(&self) -> usize {
        self.queue.borrow().capacity()
    }

    pub(super) fn queued_ids(&self) -> Vec<ScopeId> {
        let mut ids: Vec<ScopeId> = self
            .queue
            .borrow()
            .iter()
            .filter_map(RecomposeScope::upgrade)
            .filter(RecomposeScope::is_enqueued)
            .map(|scope| scope.id())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}
