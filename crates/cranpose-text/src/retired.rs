use std::{collections::VecDeque, sync::Arc};

use crate::{
    annotated_string::{AnnotatedString, HashedPlainStr, RenderString},
    text_layout_body::{CachedBody, TextLayoutBody},
};

const LOOKS: usize = 8;
// The previous scene can hold a whole run of strings. Check one more
// after a busy string, then let the next label continue the search.
const STRING_LOOKS: usize = 2;
// The most holders of a layout or a string that all let it go in a frame or
// two: the text, the scene's record of it and the draw list of the CPU
// renderer.
const PASSING_HOLDERS: usize = 3;
// The most bytes a kept string holds: a ticker's text is short, and a kept
// string holds its room.
const LONGEST: usize = 128;

/// What texts gave up while something else, as a scene or a layout in
/// flight, may still hold it, kept for the texts that change next: a text
/// that shows another string every frame, as a ticker's does, takes what it
/// gave up a frame or two before once nothing holds it, and allocates
/// nothing. The pool keeps about what texts gave up in its recent passes,
/// at most its bound, the oldest going first, and empties at rest.
#[derive(Debug)]
pub struct Retired<T> {
    items: VecDeque<T>,
    // How many items were kept when the current span of recent passes began,
    // less those taken or pushed out since: as many leave from the front
    // when the span ends.
    old: usize,
    // The passes since the span began.
    passes: u64,
    bound: usize,
}

impl<T> Retired<T> {
    /// An empty pool that keeps at most `bound` items.
    pub const fn new(bound: usize) -> Self {
        Self {
            items: VecDeque::new(),
            old: 0,
            passes: 0,
            bound,
        }
    }

    /// Whether the pool holds no retired items.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Keeps `item` for a later take.
    pub fn retire(&mut self, item: T) {
        if self.items.len() == self.bound {
            self.items.pop_front();
            self.old = self.old.saturating_sub(1);
        }
        self.items.push_back(item);
    }

    /// The oldest of the first kept items that `free` takes; those it
    /// refuses go to the back.
    pub fn take(&mut self, free: impl FnMut(&mut T) -> bool) -> Option<T> {
        self.take_within(LOOKS, free)
    }

    fn take_within(&mut self, limit: usize, mut free: impl FnMut(&mut T) -> bool) -> Option<T> {
        for _ in 0..limit.min(self.items.len()) {
            let mut item = self.items.pop_front()?;
            if free(&mut item) {
                self.old = self.old.saturating_sub(1);
                return Some(item);
            }
            self.items.push_back(item);
        }
        None
    }

    /// Begins a pass. Each `recent` passes, as many items leave from the
    /// front as were kept `recent` passes before and not taken since, so
    /// the pool keeps as many items as texts gave up in its last `recent`
    /// passes, and in the passes of a span at most twice that.
    pub fn begin_pass(&mut self, recent: u64) {
        self.passes += 1;
        if self.passes >= recent {
            self.passes = 0;
            let old = self.old.min(self.items.len());
            self.items.drain(..old);
            self.old = self.items.len();
        }
    }

    /// Drops the kept items and the room they took: the texts rest.
    pub fn clear(&mut self) {
        *self = Self::new(self.bound);
    }
}

impl Retired<CachedBody> {
    /// Keeps the room of `body`, a layout a text stops showing, for a text
    /// laid out later. Equal texts share one layout and each gives it up:
    /// the pool holds it once, as a layout held twice is never free.
    pub fn retire_layout(&mut self, body: TextLayoutBody) {
        if body.is_in_shared_cache() {
            return;
        }
        let holders = body.strong_count();
        if holders > PASSING_HOLDERS {
            return;
        }
        // The previous scene still holds the layouts at the back. When
        // they occupy half a full pool, keep the free front for this pass.
        if self.items.len() == self.bound
            && holders > 1
            && self
                .items
                .front()
                .is_some_and(|old| !old.body().shares_lines())
            && self.items[self.bound / 2].body().shares_lines()
        {
            return;
        }
        self.retire(CachedBody::new(body));
    }

    /// A kept layout that nothing else holds any more.
    pub fn free_layout(&mut self) -> Option<TextLayoutBody> {
        self.take(|kept| !kept.body().shares_lines())
            .map(CachedBody::into_body)
    }
}

impl Retired<Arc<RenderString>> {
    /// Keeps the room of `text`, a string a text stops showing, for a plain
    /// string made later: only a short string with no styles, annotations
    /// or links.
    pub fn retire_text(&mut self, text: AnnotatedString) {
        if let Some(content) = text.into_plain_content() {
            self.retire_render_string(content);
        }
    }

    /// Keeps the room of `content`, a plain string a text stops showing, when
    /// it is a short unstyled string with at most passing holders.
    pub fn retire_render_string(&mut self, content: Arc<RenderString>) {
        if Arc::strong_count(&content) <= PASSING_HOLDERS
            && content
                .plain_capacity()
                .is_some_and(|capacity| capacity <= LONGEST)
        {
            self.retire(content);
        }
    }

    /// A plain string of `text`, in the room of a retired string when
    /// nothing holds one any more.
    pub fn plain(&mut self, text: &str) -> AnnotatedString {
        if text.is_empty() {
            return AnnotatedString::default();
        }
        self.plain_of(Plain::Hashed(HashedPlainStr::new(text)))
    }

    /// Like [`Self::plain`], reusing a precomputed [`HashedPlainStr`] hash.
    pub fn plain_hashed(&mut self, text: HashedPlainStr<'_>) -> AnnotatedString {
        self.plain_of(Plain::Hashed(text))
    }

    /// [`Self::plain`] of a string the caller gives up, whose room the
    /// string keeps: a retired string nothing holds gives its shared block
    /// and lets its own room go.
    pub fn plain_owned(&mut self, text: String) -> AnnotatedString {
        self.plain_of(Plain::Owned(text))
    }

    // A plain string of `text`, in a retired string nothing holds any more
    // when one is kept. Empty text takes none. One body for both kinds of
    // text, so a build holds one copy of the search.
    fn plain_of(&mut self, text: Plain<'_>) -> AnnotatedString {
        if text.as_str().is_empty() {
            return AnnotatedString::default();
        }
        // Screen out shared strings without locking each weak count. Only
        // get_mut can confirm that the selected string is still free.
        if let Some(mut content) = self.take_within(STRING_LOOKS, |content| {
            Arc::strong_count(content) == 1 && Arc::weak_count(content) == 0
        }) && let Some(render) = Arc::get_mut(&mut content)
        {
            match text {
                Plain::Hashed(text) => render.refill_hashed_plain(text),
                Plain::Owned(text) => render.replace_plain(text),
            }
            return AnnotatedString::from(content);
        }
        match text {
            Plain::Hashed(text) => AnnotatedString::from_hashed_plain(text),
            Plain::Owned(text) => AnnotatedString::new(text),
        }
    }
}

// A plain text a retired string takes: copied with its hash, or given up with its room.
enum Plain<'a> {
    Hashed(HashedPlainStr<'a>),
    Owned(String),
}

impl Plain<'_> {
    fn as_str(&self) -> &str {
        match self {
            Self::Hashed(text) => text.text(),
            Self::Owned(text) => text,
        }
    }
}
