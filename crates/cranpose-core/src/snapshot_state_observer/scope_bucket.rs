use std::rc::Rc;

use super::ScopeEntryRef;

const TOMBSTONE_THRESHOLD: usize = 32;

type ManySlot = (usize, Option<ScopeEntryRef>);

#[derive(Default)]
pub(super) enum ObservedScopeBucket {
    #[default]
    Empty,
    One(usize, ScopeEntryRef),
    Two([(usize, ScopeEntryRef); 2]),
    Many {
        entries: Vec<ManySlot>,
        live: usize,
    },
}

impl ObservedScopeBucket {
    pub(super) fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    pub(super) fn insert(&mut self, entry_id: usize, entry: &ScopeEntryRef) {
        match self {
            Self::Empty => *self = Self::One(entry_id, Rc::clone(entry)),
            Self::One(first_id, _) => {
                if *first_id == entry_id {
                    return;
                }
                let Self::One(first_id, first_entry) = std::mem::take(self) else {
                    return;
                };
                let incoming = (entry_id, Rc::clone(entry));
                let pair = if first_id < entry_id {
                    [(first_id, first_entry), incoming]
                } else {
                    [incoming, (first_id, first_entry)]
                };
                *self = Self::Two(pair);
            }
            Self::Two([(a, _), (b, _)]) => {
                if *a == entry_id || *b == entry_id {
                    return;
                }
                self.promote_to_many(entry_id, entry);
            }
            Self::Many { entries, live } => insert_many(entries, live, entry_id, entry),
        }
    }

    #[cold]
    #[inline(never)]
    fn promote_to_many(&mut self, entry_id: usize, entry: &ScopeEntryRef) {
        let Self::Two([(a_id, a_entry), (b_id, b_entry)]) = std::mem::take(self) else {
            return;
        };
        let mut entries = Vec::with_capacity(4);
        entries.push((a_id, Some(a_entry)));
        entries.push((b_id, Some(b_entry)));
        let mut live = 2;
        insert_many(&mut entries, &mut live, entry_id, entry);
        *self = Self::Many { entries, live };
    }

    pub(super) fn remove(&mut self, entry_id: usize) -> Option<ScopeEntryRef> {
        match self {
            Self::Empty => None,
            Self::One(id, _) => {
                if *id != entry_id {
                    return None;
                }
                match std::mem::take(self) {
                    Self::One(_, removed) => Some(removed),
                    _ => None,
                }
            }
            Self::Two([(a, _), (b, _)]) => {
                if *a != entry_id && *b != entry_id {
                    return None;
                }
                let Self::Two([(a_id, a_entry), (b_id, b_entry)]) = std::mem::take(self) else {
                    return None;
                };
                if a_id == entry_id {
                    *self = Self::One(b_id, b_entry);
                    Some(a_entry)
                } else {
                    *self = Self::One(a_id, a_entry);
                    Some(b_entry)
                }
            }
            Self::Many { entries, live } => {
                let removed = remove_many(entries, live, entry_id)?;
                if *live == 0 {
                    *self = Self::Empty;
                }
                Some(removed)
            }
        }
    }

    pub(super) fn enqueue_into(&self, pending: &mut Vec<ScopeEntryRef>) {
        match self {
            Self::Empty => {}
            Self::One(_, entry) => push_if_unqueued(pending, entry),
            Self::Two([(_, a), (_, b)]) => {
                push_if_unqueued(pending, a);
                push_if_unqueued(pending, b);
            }
            Self::Many { entries, live } => {
                pending.reserve(*live);
                for (_, entry) in entries {
                    if let Some(entry) = entry {
                        push_if_unqueued(pending, entry);
                    }
                }
            }
        }
    }
}

#[inline]
fn push_if_unqueued(pending: &mut Vec<ScopeEntryRef>, entry: &ScopeEntryRef) {
    if !entry.queued.replace(true) {
        pending.push(Rc::clone(entry));
    }
}

fn insert_many(
    entries: &mut Vec<ManySlot>,
    live: &mut usize,
    entry_id: usize,
    entry: &ScopeEntryRef,
) {
    if entries.last().is_none_or(|(id, _)| *id < entry_id) {
        if let Some(last) = entries.last_mut()
            && last.1.is_none()
        {
            *last = (entry_id, Some(Rc::clone(entry)));
            *live += 1;
            return;
        }
        if entries.len() == entries.capacity()
            && entries.len() > TOMBSTONE_THRESHOLD
            && (entries.len() - *live) * 4 >= entries.len()
        {
            compact(entries);
        }
        entries.push((entry_id, Some(Rc::clone(entry))));
        *live += 1;
        return;
    }
    insert_sorted(entries, live, entry_id, entry);
}

#[cold]
#[inline(never)]
fn insert_sorted(
    entries: &mut Vec<ManySlot>,
    live: &mut usize,
    entry_id: usize,
    entry: &ScopeEntryRef,
) {
    match entries.binary_search_by_key(&entry_id, |(id, _)| *id) {
        Ok(pos) => {
            if let Some(slot) = entries.get_mut(pos)
                && slot.1.is_none()
            {
                slot.1 = Some(Rc::clone(entry));
                *live += 1;
            }
        }
        Err(pos) => {
            *live += 1;
            let item = (entry_id, Some(Rc::clone(entry)));
            let target = if pos > 0 && entries.get(pos - 1).is_some_and(|slot| slot.1.is_none()) {
                Some(pos - 1)
            } else if entries.get(pos).is_some_and(|slot| slot.1.is_none()) {
                Some(pos)
            } else {
                None
            };
            if let Some(slot) = target.and_then(|idx| entries.get_mut(idx)) {
                *slot = item;
            } else {
                entries.insert(pos, item);
            }
        }
    }
}

fn remove_many(
    entries: &mut Vec<ManySlot>,
    live: &mut usize,
    entry_id: usize,
) -> Option<ScopeEntryRef> {
    let pos = entries
        .binary_search_by_key(&entry_id, |(id, _)| *id)
        .ok()?;
    let removed = if entries.len() <= TOMBSTONE_THRESHOLD {
        entries.remove(pos).1?
    } else {
        entries.get_mut(pos)?.1.take()?
    };
    *live -= 1;
    if entries.len() > live.saturating_mul(2) {
        compact(entries);
    }
    Some(removed)
}

#[cold]
#[inline(never)]
fn compact(entries: &mut Vec<ManySlot>) {
    entries.retain(|slot| slot.1.is_some());
}
