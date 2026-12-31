use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

use cranpose_text::{AnnotatedString, HashedPlainStr, RenderString, Retired};

// Holds retired plain `RenderString`s together with an empty-pool flag so
// initial text creation skips borrowing the pool while nothing has retired.
pub(super) struct RetiredStrings {
    strings: RefCell<Retired<Arc<RenderString>>>,
    has_any: Cell<bool>,
}

impl RetiredStrings {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            strings: RefCell::new(Retired::new(limit)),
            has_any: Cell::new(false),
        }
    }

    pub(super) fn retire(&self, text: Arc<RenderString>) {
        let mut strings = self.strings.borrow_mut();
        strings.retire_render_string(text);
        self.has_any.set(!strings.is_empty());
    }

    pub(super) fn try_retire(&self, text: Arc<RenderString>) {
        if let Ok(mut strings) = self.strings.try_borrow_mut() {
            strings.retire_render_string(text);
            self.has_any.set(!strings.is_empty());
        }
    }

    pub(super) fn plain(&self, text: &str) -> AnnotatedString {
        let mut strings = self.strings.borrow_mut();
        let result = strings.plain(text);
        self.has_any.set(!strings.is_empty());
        result
    }

    #[inline]
    pub(super) fn plain_hashed(&self, text: HashedPlainStr<'_>) -> AnnotatedString {
        if !self.has_any.get() {
            return AnnotatedString::from_hashed_plain(text);
        }
        self.plain_hashed_retired(text)
    }

    #[cold]
    #[inline(never)]
    fn plain_hashed_retired(&self, text: HashedPlainStr<'_>) -> AnnotatedString {
        let mut strings = self.strings.borrow_mut();
        let result = strings.plain_hashed(text);
        self.has_any.set(!strings.is_empty());
        result
    }

    pub(super) fn plain_owned(&self, text: String) -> AnnotatedString {
        let mut strings = self.strings.borrow_mut();
        let result = strings.plain_owned(text);
        self.has_any.set(!strings.is_empty());
        result
    }

    pub(super) fn begin_pass(&self, idle_passes: u64) {
        let mut strings = self.strings.borrow_mut();
        strings.begin_pass(idle_passes);
        self.has_any.set(!strings.is_empty());
    }

    pub(super) fn clear(&self) {
        self.strings.borrow_mut().clear();
        self.has_any.set(false);
    }
}
