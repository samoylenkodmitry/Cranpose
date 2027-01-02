use std::{collections::VecDeque, mem, time::Duration};

use web_time::Instant;

use super::{TextFieldBuffer, TextFieldValue, TextRange};

const CAPACITY: usize = 100;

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

/// One stretch of a text that an edit replaced.
pub(super) struct TextChange {
    start: usize,
    removed: String,
    inserted: String,
    selection_before: TextRange,
    selection_after: TextRange,
    composition_before: Option<TextRange>,
    composition_after: Option<TextRange>,
    made_at: Instant,
}

impl TextChange {
    /// What `after` changed in the text of `before`, if it changed any.
    pub(super) fn between(before: &TextFieldValue, after: &TextFieldBuffer) -> Option<Self> {
        let run = after.changed_run(&before.text)?;
        Some(Self {
            start: run.start,
            removed: run.removed.to_owned(),
            inserted: run.inserted.to_owned(),
            selection_before: before.selection,
            selection_after: after.selection(),
            composition_before: before.composition,
            composition_after: after.composition(),
            made_at: Instant::now(),
        })
    }

    fn kind(&self) -> ChangeKind {
        if self.removed.is_empty() {
            if matches!(self.inserted.as_str(), "\n" | "\r\n") {
                ChangeKind::Alone
            } else {
                ChangeKind::Typing
            }
        } else if self.inserted.is_empty()
            && self.selection_before.collapsed()
            && self.selection_after.collapsed()
        {
            if self.selection_before.start > self.selection_after.start {
                ChangeKind::Backspace
            } else {
                ChangeKind::DeleteForward
            }
        } else {
            ChangeKind::Alone
        }
    }

    /// Takes in `next` where it changes the composition that this change
    /// left: to a person the text of an input method is one change, however
    /// often the method replaces it.
    fn absorb_composing(&mut self, next: &Self) -> bool {
        if next.composition_before.is_none() || next.composition_before != self.composition_after {
            return false;
        }
        let Some(from) = next.start.checked_sub(self.start) else {
            return false;
        };
        let run = from..from + next.removed.len();
        if self.inserted.get(run.clone()) != Some(next.removed.as_str()) {
            return false;
        }
        self.inserted.replace_range(run, &next.inserted);
        self.selection_after = next.selection_after;
        self.composition_after = next.composition_after;
        true
    }

    /// Takes in `next`, made right after this change. Returns whether the two
    /// are one change to a person.
    fn absorb(&mut self, next: &Self) -> bool {
        let kind = self.kind();
        if kind != next.kind() || next.made_at.duration_since(self.made_at) >= JOIN_WINDOW {
            return false;
        }
        match kind {
            ChangeKind::Typing if self.start + self.inserted.len() == next.start => {
                self.inserted.push_str(&next.inserted);
            }
            ChangeKind::Backspace if next.start + next.removed.len() == self.start => {
                self.removed.insert_str(0, &next.removed);
                self.start = next.start;
            }
            ChangeKind::DeleteForward if next.start == self.start => {
                self.removed.push_str(&next.removed);
            }
            _ => return false,
        }
        self.selection_after = next.selection_after;
        self.composition_after = next.composition_after;
        true
    }

    /// The value after this change is taken back from `current` or made in it
    /// again. `None` when `current` does not hold what the change left there.
    pub(super) fn stepped(
        &self,
        step: HistoryStep,
        current: &TextFieldValue,
    ) -> Option<TextFieldValue> {
        let (present, wanted, selection) = match step {
            HistoryStep::Undo => (&self.inserted, &self.removed, self.selection_before),
            HistoryStep::Redo => (&self.removed, &self.inserted, self.selection_after),
        };
        let (head, rest) = current.text.split_at_checked(self.start)?;
        let tail = rest.strip_prefix(present.as_str())?;
        let text = [head, wanted, tail].concat();
        Some(TextFieldValue::with_selection(text, selection))
    }
}

/// The changes of a text that can be taken back and made again.
#[derive(Default)]
pub(super) struct EditHistory {
    done: VecDeque<TextChange>,
    undone: Vec<TextChange>,
    /// Whether the next change may join the last one.
    group_open: bool,
}

impl EditHistory {
    pub(super) fn record(&mut self, change: TextChange) {
        self.undone.clear();
        let joins = mem::replace(&mut self.group_open, true);
        if let Some(last) = self.done.back_mut()
            && (last.absorb_composing(&change) || joins && last.absorb(&change))
        {
            if last.removed.is_empty() && last.inserted.is_empty() {
                self.done.pop_back();
            }
            return;
        }
        if self.done.len() == CAPACITY {
            self.done.pop_front();
        }
        self.done.push_back(change);
    }

    pub(super) fn end_group(&mut self) {
        self.group_open = false;
    }

    /// The composition ended or moved with no change of the text.
    pub(super) fn end_composition(&mut self) {
        if let Some(last) = self.done.back_mut() {
            last.composition_after = None;
        }
    }

    pub(super) fn steps(&self) -> HistorySteps {
        HistorySteps {
            undo: !self.done.is_empty(),
            redo: !self.undone.is_empty(),
        }
    }

    /// Takes the change that `step` goes over. It comes back through
    /// [`Self::went`] once the text made the step.
    pub(super) fn take(&mut self, step: HistoryStep) -> Option<TextChange> {
        self.end_group();
        match step {
            HistoryStep::Undo => self.done.pop_back(),
            HistoryStep::Redo => self.undone.pop(),
        }
    }

    pub(super) fn went(&mut self, step: HistoryStep, change: TextChange) {
        match step {
            HistoryStep::Undo => self.undone.push(change),
            HistoryStep::Redo => self.done.push_back(change),
        }
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}
