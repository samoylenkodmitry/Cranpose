// The ids a list of changed nodes took since it was last taken: a second
// note of a node in the same take is dropped with a bit test, where a hash
// set hashed the id and probed its groups.

use cranpose_core::NodeId;

// The ids one page holds, a bit each.
const PAGE_IDS: usize = 4096;
const PAGE_WORDS: usize = PAGE_IDS / 64;

// The ids of one range a take noted.
struct Page {
    // The take the bits belong to: a page of another take holds no note.
    take: u64,
    bits: [u64; PAGE_WORDS],
}

// The ids noted in the running take of a list, in pages of a bit an id by
// the id's range: ids come from a counter, so a screen's ids share a few
// pages. A take is a number other than 0 that the list moves on from when it
// is taken, which leaves every page behind at once; a range without a page
// takes one another take left, so the pages are as many as one take's
// ranges.
#[derive(Default)]
pub(crate) struct NotedIds {
    pages: Vec<Option<Box<Page>>>,
}

impl NotedIds {
    // Notes `id` in the take `take`, and says whether the take had not noted
    // it yet.
    #[inline]
    pub(crate) fn note(&mut self, id: NodeId, take: u64) -> bool {
        match self.pages.get_mut(id.0 / PAGE_IDS) {
            Some(Some(page)) if page.take == take => {
                let word = &mut page.bits[id.0 / 64 % PAGE_WORDS];
                let bit = 1 << (id.0 % 64);
                let fresh = *word & bit == 0;
                *word |= bit;
                fresh
            }
            _ => self.note_in_new_page(id, take),
        }
    }

    // Notes `id`, the first id of its range the take `take` notes.
    #[cold]
    #[inline(never)]
    fn note_in_new_page(&mut self, id: NodeId, take: u64) -> bool {
        let index = id.0 / PAGE_IDS;
        if self.pages.len() <= index {
            self.pages.resize_with(index + 1, || None);
        }
        let mut page = match self.pages[index].take() {
            Some(page) => page,
            None => self.take_left_page(take).unwrap_or_else(|| {
                Box::new(Page {
                    take: 0,
                    bits: [0; PAGE_WORDS],
                })
            }),
        };
        page.take = take;
        page.bits = [0; PAGE_WORDS];
        page.bits[id.0 / 64 % PAGE_WORDS] = 1 << (id.0 % 64);
        self.pages[index] = Some(page);
        true
    }

    // A page that a take other than `take` left, out of its range.
    fn take_left_page(&mut self, take: u64) -> Option<Box<Page>> {
        self.pages
            .iter_mut()
            .find(|page| page.as_ref().is_some_and(|page| page.take != take))
            .and_then(Option::take)
    }

    // Frees the pages that takes other than `take` left.
    pub(crate) fn trim(&mut self, take: u64) {
        for page in &mut self.pages {
            if page.as_ref().is_some_and(|page| page.take != take) {
                *page = None;
            }
        }
        while self.pages.last().is_some_and(Option::is_none) {
            self.pages.pop();
        }
        self.pages.shrink_to_fit();
    }
}
