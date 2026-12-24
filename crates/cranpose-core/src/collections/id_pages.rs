//! A table of values by an id that a counter hands out, such as a stable
//! node id: live ids cluster and retire roughly in the order they were made,
//! so a two-level radix table holds them (with a directory tier for sparse
//! far ids). A lookup reads two arrays where a hash map hashed the id and
//! probed its groups. A page is freed once all of its values are vacant, and
//! one spare page waits for the next range the counter reaches.

/// The ids one page of an [`IdPages`] holds unless it names another count.
pub const PAGE_LEN: usize = 128;
/// The pages one directory of an [`IdPages`] lists unless it names another
/// count.
pub const DIRECTORY_LEN: usize = 128;

// Pages held directly in a flat array before spilling to directories:
// 4096 pages cover 524,288 ids at `PAGE_LEN = 128` in two array reads.
const DIRECT_PAGES: usize = 4096;

/// A value an [`IdPages`] entry holds, with the state an entry without a
/// value is in.
pub trait Vacant {
    /// The state of an entry that holds nothing.
    fn vacant() -> Self;

    /// Whether the entry holds nothing.
    fn is_vacant(&self) -> bool;
}

impl<T> Vacant for Option<T> {
    fn vacant() -> Self {
        None
    }

    fn is_vacant(&self) -> bool {
        self.is_none()
    }
}

struct Page<T, const PAGE: usize> {
    entries: [T; PAGE],
    occupied: usize,
}

impl<T: Vacant, const PAGE: usize> Page<T, PAGE> {
    fn new() -> Box<Self> {
        Box::new(Self {
            entries: std::array::from_fn(|_| T::vacant()),
            occupied: 0,
        })
    }
}

struct Directory<T, const PAGE: usize, const DIRECTORY: usize> {
    pages: [Option<Box<Page<T, PAGE>>>; DIRECTORY],
    occupied: usize,
}

impl<T, const PAGE: usize, const DIRECTORY: usize> Directory<T, PAGE, DIRECTORY> {
    fn new() -> Box<Self> {
        Box::new(Self {
            pages: std::array::from_fn(|_| None),
            occupied: 0,
        })
    }
}

#[inline]
fn split_page<const PAGE: usize>(id: usize) -> (usize, usize) {
    const {
        assert!(PAGE.is_power_of_two(), "pages split an id by its low bits");
    };
    (id >> PAGE.trailing_zeros(), id & (PAGE - 1))
}

#[inline]
fn split_far<const DIRECTORY: usize>(page_index: usize) -> (usize, usize) {
    const {
        assert!(
            DIRECTORY.is_power_of_two(),
            "directories split a page index by its low bits"
        );
    };
    let far = page_index - DIRECT_PAGES;
    (far >> DIRECTORY.trailing_zeros(), far & (DIRECTORY - 1))
}

/// Values by id in pages of `PAGE` ids, which come and go with the values,
/// listed directly for low ids and in directories of `DIRECTORY` pages for
/// far ids. Both counts are powers of two: a table of few values takes
/// smaller ones.
pub struct IdPages<T, const PAGE: usize = PAGE_LEN, const DIRECTORY: usize = DIRECTORY_LEN> {
    direct: Vec<Option<Box<Page<T, PAGE>>>>,
    directories: Vec<Option<Box<Directory<T, PAGE, DIRECTORY>>>>,
    occupied: usize,
    pages: usize,
    spare: Option<Box<Page<T, PAGE>>>,
}

impl<T, const PAGE: usize, const DIRECTORY: usize> Default for IdPages<T, PAGE, DIRECTORY> {
    fn default() -> Self {
        Self {
            direct: Vec::new(),
            directories: Vec::new(),
            occupied: 0,
            pages: 0,
            spare: None,
        }
    }
}

impl<T: Vacant, const PAGE: usize, const DIRECTORY: usize> IdPages<T, PAGE, DIRECTORY> {
    /// The entry of `id`, vacant or not; `None` when no page holds it, so
    /// it is vacant.
    #[inline]
    pub fn entry(&self, id: usize) -> Option<&T> {
        let (page_index, entry_index) = split_page::<PAGE>(id);
        if let Some(slot) = self.direct.get(page_index) {
            return slot.as_deref().map(|page| &page.entries[entry_index]);
        }
        if page_index >= DIRECT_PAGES {
            return self.far_entry(page_index, entry_index);
        }
        None
    }

    /// The entry of `id` to change in place, which must stay as vacant or
    /// held as it was: [`Self::update`] changes that. `None` when no page
    /// holds it.
    #[inline]
    pub fn entry_mut(&mut self, id: usize) -> Option<&mut T> {
        let (page_index, entry_index) = split_page::<PAGE>(id);
        if page_index < self.direct.len() {
            return self.direct[page_index]
                .as_deref_mut()
                .map(|page| &mut page.entries[entry_index]);
        }
        if page_index >= DIRECT_PAGES {
            return self.far_entry_mut(page_index, entry_index);
        }
        None
    }

    #[cold]
    #[inline(never)]
    fn far_entry(&self, page_index: usize, entry_index: usize) -> Option<&T> {
        let (directory_index, offset) = split_far::<DIRECTORY>(page_index);
        self.directories
            .get(directory_index)
            .and_then(Option::as_deref)
            .and_then(|directory| directory.pages[offset].as_deref())
            .map(|page| &page.entries[entry_index])
    }

    #[cold]
    #[inline(never)]
    fn far_entry_mut(&mut self, page_index: usize, entry_index: usize) -> Option<&mut T> {
        let (directory_index, offset) = split_far::<DIRECTORY>(page_index);
        self.directories
            .get_mut(directory_index)
            .and_then(Option::as_deref_mut)
            .and_then(|directory| directory.pages[offset].as_deref_mut())
            .map(|page| &mut page.entries[entry_index])
    }

    #[cold]
    #[inline(never)]
    fn allocate_page(&mut self, page_index: usize) -> &mut Page<T, PAGE> {
        if page_index < DIRECT_PAGES {
            if self.direct.len() <= page_index {
                self.direct.resize_with(page_index + 1, || None);
            }
            if self.direct[page_index].is_none() {
                self.direct[page_index] = Some(self.spare.take().unwrap_or_else(Page::new));
                self.pages += 1;
            }
            return self.direct[page_index]
                .as_deref_mut()
                .expect("direct page allocated above");
        }
        let (directory_index, offset) = split_far::<DIRECTORY>(page_index);
        if self.directories.len() <= directory_index {
            self.directories.resize_with(directory_index + 1, || None);
        }
        let directory = self.directories[directory_index].get_or_insert_with(Directory::new);
        if directory.pages[offset].is_none() {
            directory.pages[offset] = Some(self.spare.take().unwrap_or_else(Page::new));
            directory.occupied += 1;
            self.pages += 1;
        }
        directory.pages[offset]
            .as_deref_mut()
            .expect("far page allocated above")
    }

    #[cold]
    #[inline(never)]
    fn release_empty_page(&mut self, page_index: usize) {
        if page_index < DIRECT_PAGES {
            if let Some(slot) = self.direct.get_mut(page_index)
                && let Some(freed) = slot.take()
            {
                self.pages -= 1;
                if self.spare.is_none() {
                    self.spare = Some(freed);
                }
            }
            trim_trailing_none(&mut self.direct);
            return;
        }
        let (directory_index, offset) = split_far::<DIRECTORY>(page_index);
        if let Some(directory) = self
            .directories
            .get_mut(directory_index)
            .and_then(Option::as_deref_mut)
        {
            free_directory_page(directory, offset, &mut self.pages, &mut self.spare);
            if directory.occupied == 0 {
                self.directories[directory_index] = None;
                trim_trailing_none(&mut self.directories);
            }
        }
    }

    #[inline]
    fn ensure_page_mut(&mut self, page_index: usize) -> &mut Page<T, PAGE> {
        if self.direct.get(page_index).is_some_and(Option::is_some) {
            return self.direct[page_index]
                .as_deref_mut()
                .expect("direct page checked present above");
        }
        self.allocate_page(page_index)
    }

    /// Stores a non-vacant `value` at `id`, allocating its page if it has none.
    #[cold]
    #[inline(never)]
    pub fn insert_held(&mut self, id: usize, value: T) {
        debug_assert!(
            !value.is_vacant(),
            "insert_held requires a non-vacant value"
        );
        let (page_index, entry_index) = split_page::<PAGE>(id);
        let page = self.ensure_page_mut(page_index);
        let entry = &mut page.entries[entry_index];
        let was_vacant = entry.is_vacant();
        *entry = value;
        if was_vacant {
            page.occupied += 1;
            self.occupied += 1;
        }
    }

    /// Changes `id`'s entry, allocating its page if it has none and freeing
    /// the page once all of its entries are vacant.
    pub fn update(&mut self, id: usize, change: impl FnOnce(&mut T)) {
        let (page_index, entry_index) = split_page::<PAGE>(id);
        let page = self.ensure_page_mut(page_index);
        let entry = &mut page.entries[entry_index];
        let held_before = usize::from(!entry.is_vacant());
        change(entry);
        let held_after = usize::from(!entry.is_vacant());
        page.occupied = page.occupied + held_after - held_before;
        let page_empty = page.occupied == 0;
        self.occupied = self.occupied + held_after - held_before;
        if page_empty {
            self.release_empty_page(page_index);
        }
    }

    /// Makes vacant every held entry for which `keep` says no, freeing the
    /// pages that empty.
    #[inline]
    pub fn retain(&mut self, mut keep: impl FnMut(usize, &T) -> bool) {
        self.retain_dyn(&mut keep);
    }

    #[inline(never)]
    fn retain_dyn(&mut self, keep: &mut dyn FnMut(usize, &T) -> bool) {
        let page_bits = PAGE.trailing_zeros();
        for page_index in 0..self.direct.len() {
            let Some(page) = self.direct[page_index].as_deref_mut() else {
                continue;
            };
            let base = page_index << page_bits;
            for (offset, entry) in page.entries.iter_mut().enumerate() {
                if entry.is_vacant() || keep(base | offset, entry) {
                    continue;
                }
                *entry = T::vacant();
                page.occupied -= 1;
                self.occupied -= 1;
            }
            if page.occupied == 0 {
                let freed = self.direct[page_index].take();
                self.pages -= 1;
                if self.spare.is_none() {
                    self.spare = freed;
                }
            }
        }
        trim_trailing_none(&mut self.direct);

        let dir_bits = DIRECTORY.trailing_zeros();
        for directory_index in 0..self.directories.len() {
            let Some(directory) = self.directories[directory_index].as_deref_mut() else {
                continue;
            };
            for offset in 0..DIRECTORY {
                let Some(page) = directory.pages[offset].as_deref_mut() else {
                    continue;
                };
                let page_number = DIRECT_PAGES + (directory_index << dir_bits) + offset;
                let base = page_number << page_bits;
                for (entry_offset, entry) in page.entries.iter_mut().enumerate() {
                    if entry.is_vacant() || keep(base | entry_offset, entry) {
                        continue;
                    }
                    *entry = T::vacant();
                    page.occupied -= 1;
                    self.occupied -= 1;
                }
                if page.occupied == 0 {
                    free_directory_page(directory, offset, &mut self.pages, &mut self.spare);
                }
            }
            if directory.occupied == 0 {
                self.directories[directory_index] = None;
            }
        }
        trim_trailing_none(&mut self.directories);
    }

    #[inline]
    pub(crate) fn for_each_held(&self, mut visit: impl FnMut(usize, &T)) {
        self.for_each_held_dyn(&mut visit);
    }

    #[inline(never)]
    fn for_each_held_dyn(&self, visit: &mut dyn FnMut(usize, &T)) {
        let page_bits = PAGE.trailing_zeros();
        for (page_index, slot) in self.direct.iter().enumerate() {
            let Some(page) = slot.as_deref() else {
                continue;
            };
            let base = page_index << page_bits;
            for (offset, entry) in page.entries.iter().enumerate() {
                if !entry.is_vacant() {
                    visit(base | offset, entry);
                }
            }
        }
        let dir_bits = DIRECTORY.trailing_zeros();
        for (directory_index, dir_slot) in self.directories.iter().enumerate() {
            let Some(directory) = dir_slot.as_deref() else {
                continue;
            };
            for (offset, page_slot) in directory.pages.iter().enumerate() {
                let Some(page) = page_slot.as_deref() else {
                    continue;
                };
                let base = (DIRECT_PAGES + (directory_index << dir_bits) + offset) << page_bits;
                for (entry_offset, entry) in page.entries.iter().enumerate() {
                    if !entry.is_vacant() {
                        visit(base | entry_offset, entry);
                    }
                }
            }
        }
    }

    pub(crate) fn for_each_held_mut(&mut self, mut visit: impl FnMut(usize, &mut T)) {
        let page_bits = PAGE.trailing_zeros();
        for (page_index, slot) in self.direct.iter_mut().enumerate() {
            let Some(page) = slot.as_deref_mut() else {
                continue;
            };
            let base = page_index << page_bits;
            for (offset, entry) in page.entries.iter_mut().enumerate() {
                if !entry.is_vacant() {
                    visit(base | offset, entry);
                }
            }
        }
        let dir_bits = DIRECTORY.trailing_zeros();
        for (directory_index, dir_slot) in self.directories.iter_mut().enumerate() {
            let Some(directory) = dir_slot.as_deref_mut() else {
                continue;
            };
            for (offset, page_slot) in directory.pages.iter_mut().enumerate() {
                let Some(page) = page_slot.as_deref_mut() else {
                    continue;
                };
                let base = (DIRECT_PAGES + (directory_index << dir_bits) + offset) << page_bits;
                for (entry_offset, entry) in page.entries.iter_mut().enumerate() {
                    if !entry.is_vacant() {
                        visit(base | entry_offset, entry);
                    }
                }
            }
        }
    }

    /// The entries that hold a value.
    pub fn occupied(&self) -> usize {
        self.occupied
    }

    /// The ids the allocated pages can hold.
    pub fn capacity(&self) -> usize {
        self.pages * PAGE
    }
}

fn trim_trailing_none<T>(slots: &mut Vec<Option<T>>) {
    while slots.last().is_some_and(Option::is_none) {
        slots.pop();
    }
    if slots.is_empty() {
        slots.shrink_to_fit();
    }
}

// Frees an empty page, keeping it as the spare when there is none.
fn free_directory_page<T, const PAGE: usize, const DIRECTORY: usize>(
    directory: &mut Directory<T, PAGE, DIRECTORY>,
    page_index: usize,
    pages: &mut usize,
    spare: &mut Option<Box<Page<T, PAGE>>>,
) {
    let freed = directory.pages[page_index].take();
    directory.occupied -= 1;
    *pages -= 1;
    if spare.is_none() {
        *spare = freed;
    }
}
