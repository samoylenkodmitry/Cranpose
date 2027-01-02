use std::{collections::VecDeque, mem, time::Duration};

use web_time::Instant;

use super::{TextFieldBuffer, TextFieldValue, TextRange, buffer::ChangedRun};

const CAPACITY: usize = 100;

/// The bytes that the history of an edited text holds from the start, so that
/// typing a few sentences moves nothing.
const TEXTS_ROOM: usize = 1024;

const FIRST_CHANGES: usize = 16;

/// An edit joins the group before it for this long after the group's first
/// edit, as in Compose.
const JOIN_WINDOW: Duration = Duration::from_secs(5);

/// Which way the edit history can go now.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct HistorySteps {
    pub(super) undo: bool,
    pub(super) redo: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum HistoryStep {
    Undo,
    Redo,
}

#[derive(Clone, Copy, PartialEq)]
enum ChangeKind {
    Typing,
    Backspace,
    DeleteForward,
    /// A change that stands alone: a replacement, a new line, a deleted
    /// selection.
    Alone,
}

/// An edit that changed a text, before the history takes it in.
pub(super) struct Edit<'a> {
    run: ChangedRun<'a>,
    selection_before: TextRange,
    selection_after: TextRange,
    composition_before: Option<TextRange>,
    composition_after: Option<TextRange>,
}

impl<'a> Edit<'a> {
    /// What `after` changed in the text of `before`, if it changed any.
    pub(super) fn between(before: &'a TextFieldValue, after: &'a TextFieldBuffer) -> Option<Self> {
        Some(Self {
            run: after.changed_run(&before.text)?,
            selection_before: before.selection,
            selection_after: after.selection(),
            composition_before: before.composition,
            composition_after: after.composition(),
        })
    }

    fn kind(&self) -> ChangeKind {
        let ChangedRun {
            removed, inserted, ..
        } = self.run;
        let (before, after) = (self.selection_before, self.selection_after);
        if removed.is_empty() {
            if matches!(inserted, "\n" | "\r\n") {
                ChangeKind::Alone
            } else {
                ChangeKind::Typing
            }
        } else if inserted.is_empty() && before.collapsed() && after.collapsed() {
            if before.start > after.start {
                ChangeKind::Backspace
            } else {
                ChangeKind::DeleteForward
            }
        } else {
            ChangeKind::Alone
        }
    }
}

/// One stretch of a text that one or more edits replaced.
struct TextChange {
    start: usize,
    // The bytes of `EditHistory::texts` that this change holds: the text it
    // took out and after it the text it put in.
    removed: usize,
    inserted: usize,
    kind: ChangeKind,
    selection_before: TextRange,
    selection_after: TextRange,
    composition_after: Option<TextRange>,
    made_at: Instant,
}

impl TextChange {
    fn held(&self) -> usize {
        self.removed + self.inserted
    }

    /// Takes in `next` where it changes the composition that this change
    /// left: to a person the text of an input method is one change, however
    /// often the method replaces it. `texts` ends with this change's text.
    fn absorb_composing(&mut self, next: &Edit<'_>, texts: &mut String) -> bool {
        if next.composition_before.is_none() || next.composition_before != self.composition_after {
            return false;
        }
        let Some(from) = next.run.start.checked_sub(self.start) else {
            return false;
        };
        let from = texts.len() - self.inserted + from;
        let replaced = from..from + next.run.removed.len();
        if texts.get(replaced.clone()) != Some(next.run.removed) {
            return false;
        }
        texts.replace_range(replaced, next.run.inserted);
        self.inserted = self.inserted - next.run.removed.len() + next.run.inserted.len();
        true
    }

    /// Takes in `next`, made right after this change. Returns whether the two
    /// are one change to a person. `texts` ends with this change's text.
    fn absorb(&mut self, next: &Edit<'_>, texts: &mut String) -> bool {
        if self.kind != next.kind() || self.made_at.elapsed() >= JOIN_WINDOW {
            return false;
        }
        let run = &next.run;
        match self.kind {
            ChangeKind::Typing if self.start + self.inserted == run.start => {
                texts.push_str(run.inserted);
                self.inserted += run.inserted.len();
            }
            ChangeKind::Backspace if run.start + run.removed.len() == self.start => {
                texts.insert_str(texts.len() - self.removed, run.removed);
                self.removed += run.removed.len();
                self.start = run.start;
            }
            ChangeKind::DeleteForward if run.start == self.start => {
                texts.push_str(run.removed);
                self.removed += run.removed.len();
            }
            _ => return false,
        }
        true
    }
}

/// The changes of a text that can be taken back and made again.
#[derive(Default)]
pub(super) struct EditHistory {
    // The changes that stand in the text and after them the undone ones.
    changes: VecDeque<TextChange>,
    // The texts of `changes`, one after the other.
    texts: String,
    // How many changes stand, and how many bytes of `texts` are theirs.
    done: usize,
    done_texts: usize,
    /// Whether the next change may join the last one.
    group_open: bool,
}

impl EditHistory {
    pub(super) fn record(&mut self, edit: &Edit<'_>) {
        self.changes.truncate(self.done);
        self.texts.truncate(self.done_texts);
        if self.texts.capacity() == 0 {
            self.texts.reserve(TEXTS_ROOM);
        }
        let joins = mem::replace(&mut self.group_open, true);
        if let Some(last) = self.changes.back_mut()
            && (last.absorb_composing(edit, &mut self.texts)
                || joins && last.absorb(edit, &mut self.texts))
        {
            last.selection_after = edit.selection_after;
            last.composition_after = edit.composition_after;
            if last.held() == 0 {
                self.changes.pop_back();
            }
        } else {
            if self.changes.len() == CAPACITY
                && let Some(oldest) = self.changes.pop_front()
            {
                self.texts.drain(..oldest.held());
            }
            let ChangedRun {
                start,
                removed,
                inserted,
            } = edit.run;
            self.texts.push_str(removed);
            self.texts.push_str(inserted);
            self.reserve_change();
            self.changes.push_back(TextChange {
                start,
                removed: removed.len(),
                inserted: inserted.len(),
                kind: edit.kind(),
                selection_before: edit.selection_before,
                selection_after: edit.selection_after,
                composition_after: edit.composition_after,
                made_at: Instant::now(),
            });
        }
        self.done = self.changes.len();
        self.done_texts = self.texts.len();
    }

    // Room for a few changes at first, then for all that the history may hold:
    // a list that doubles would move its changes more often and end larger.
    fn reserve_change(&mut self) {
        let held = self.changes.len();
        if held == self.changes.capacity() {
            let room = if held < FIRST_CHANGES {
                FIRST_CHANGES
            } else {
                CAPACITY
            };
            self.changes.reserve_exact(room - held);
        }
    }

    pub(super) fn end_group(&mut self) {
        self.group_open = false;
    }

    /// The composition ended or moved with no change of the text.
    pub(super) fn end_composition(&mut self) {
        let last = self.done.checked_sub(1);
        if let Some(last) = last.and_then(|last| self.changes.get_mut(last)) {
            last.composition_after = None;
        }
    }

    pub(super) fn steps(&self) -> HistorySteps {
        HistorySteps {
            undo: self.done > 0,
            redo: self.done < self.changes.len(),
        }
    }

    /// Goes one change back or on from `current` and returns the value there.
    /// `None` when there is no such change, or when `current` does not hold
    /// what the change left: then the history is empty after the call.
    pub(super) fn step(
        &mut self,
        step: HistoryStep,
        current: &TextFieldValue,
    ) -> Option<TextFieldValue> {
        self.end_group();
        let at = match step {
            HistoryStep::Undo => self.done.checked_sub(1)?,
            HistoryStep::Redo => self.done,
        };
        let change = self.changes.get(at)?;
        let from = match step {
            HistoryStep::Undo => self.done_texts - change.held(),
            HistoryStep::Redo => self.done_texts,
        };
        let texts = self.texts.get(from..from + change.held())?;
        let (removed, inserted) = texts.split_at(change.removed);
        let (present, wanted, selection) = match step {
            HistoryStep::Undo => (inserted, removed, change.selection_before),
            HistoryStep::Redo => (removed, inserted, change.selection_after),
        };
        let stepped = current
            .text
            .split_at_checked(change.start)
            .and_then(|(head, rest)| Some([head, wanted, rest.strip_prefix(present)?].concat()));
        let Some(text) = stepped else {
            // A snapshot that was dropped took back edits that stand here.
            *self = Self::default();
            return None;
        };
        (self.done, self.done_texts) = match step {
            HistoryStep::Undo => (at, from),
            HistoryStep::Redo => (at + 1, from + change.held()),
        };
        Some(TextFieldValue::with_selection(text, selection))
    }
}
