// The write that ends a translate step: what a translated container holds
// once its children moved, in one call. One props edit takes the place of
// one for its translated offset and one for its pointer handling.

use std::rc::Rc;

use cranpose_core::RecordId;
use cranpose_ui::Point;

use super::{Item, RecordEvent, RecordFlags, SceneStore};
use crate::graph::HitTestNode;

pub(crate) struct TranslatedWrite<'a> {
    // `None` for a container outside a translated content context.
    pub(crate) translated_content_offset: Option<Point>,
    // `None` when the step kept the container's items.
    pub(crate) items: Option<&'a [Item]>,
    pub(crate) hit_test: Option<HitTestNode>,
    pub(crate) origin_sinks: bool,
    // Snapshot of the record's own draw items before the translate step rewrote them.
    pub(crate) before_own_draws: super::OwnDrawsStamp,
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SceneStore {
    // Writes the item handles of `id` after recording its own draws again.
    // The caller notes a content change only when the own draws differ.
    pub(crate) fn replace_redrawn_items(&mut self, id: RecordId, items: &[Item]) {
        if self.replace_items(id, items) {
            self.stale(id.index());
        }
    }

    // Writes `write` into `id`, whose content the update in progress
    // changed. The draws and children no longer among its items stay in the
    // store: the caller removes them.
    pub(crate) fn write_translated(&mut self, id: RecordId, write: TranslatedWrite<'_>) {
        let TranslatedWrite {
            translated_content_offset,
            items,
            hit_test,
            origin_sinks,
            before_own_draws,
        } = write;
        let index = id.index();
        let (offset_changed, same_handlers) =
            self.write_translated_props(id, translated_content_offset, hit_test);
        // The content change noted before the step or below leaves the
        // container's containment and reach to be worked out again.
        let children_changed = !before_own_draws.is_noted()
            && items.is_some_and(|items| !super::facts::same_children(self.items(id), items));
        let items_replaced = items.is_some_and(|items| self.replace_items(id, items));
        let own_draws_changed = before_own_draws.changed(self.layer(id));
        let flags = self.tree[index].flags;
        let flags = if origin_sinks {
            flags.with(RecordFlags::ORIGIN_SINKS)
        } else {
            flags.without(RecordFlags::ORIGIN_SINKS)
        };
        let flags_written = self.write_flag_row(index, flags);
        if flags_written && let Some(parent) = self.tree[index].parent {
            self.stale(parent.index());
        }
        if before_own_draws.is_noted() {
            self.note_rewrite(id, before_own_draws);
            return;
        }
        if !(offset_changed
            || children_changed
            || own_draws_changed
            || !same_handlers
            || flags_written)
        {
            if items_replaced {
                self.stale(index);
            }
            return;
        }
        // A container that draws nothing of its own and keeps its children,
        // handlers and flags changes only in the offset it moves them by.
        if translated_content_offset.is_some()
            && same_handlers
            && !items_replaced
            && !flags_written
            && self.items(id).iter().all(|item| item.as_child().is_some())
        {
            self.note_translate_step(id);
        }
        self.note_content_change(id);
    }

    // Notes that the update in progress changed the properties of `id` and
    // what it draws with them, as a resize does.
    pub(crate) fn note_resize(&mut self, id: RecordId) {
        if self.content_rev(id) != self.update() {
            self.log(RecordEvent::Changed, id);
        }
        self.note_content_change(id);
    }

    // Notes a content change of `id`, whose draws a step rewrote after it took
    // `before`. A record that noted one before the step only leaves what
    // follows from its draws to be worked out again.
    pub(crate) fn note_rewrite(&mut self, id: RecordId, before: super::OwnDrawsStamp) {
        if before.is_noted() {
            self.stale(id.index());
            super::facts::forget_own(self, id.index());
        } else {
            self.note_content_change(id);
        }
    }

    // Notes the rewrite of the own draws of `id` when they differ from
    // `before`.
    pub(crate) fn note_redraw(&mut self, id: RecordId, before: super::OwnDrawsStamp) {
        if before.is_noted() || before.changed(self.layer(id)) {
            self.note_rewrite(id, before);
        }
    }

    fn write_translated_props(
        &mut self,
        id: RecordId,
        translated_content_offset: Option<Point>,
        hit_test: Option<HitTestNode>,
    ) -> (bool, bool) {
        let mut offset_changed = false;
        let mut same_handlers = true;
        // A container outside a translated content context with no pointer
        // handling edits no props.
        if translated_content_offset.is_some()
            || hit_test.is_some()
            || self.props(id).is_some_and(|props| props.hit_test.is_some())
        {
            self.edit_props(id, |props| {
                if let Some(offset) = translated_content_offset {
                    offset_changed = props.translated_content_offset != offset;
                    props.translated_content_offset = offset;
                }
                same_handlers = match (&props.hit_test, &hit_test) {
                    (Some(held), Some(now)) => Rc::ptr_eq(&held.handlers, &now.handlers),
                    (None, None) => true,
                    (Some(_), None) | (None, Some(_)) => false,
                };
                props.hit_test = hit_test;
            });
        }
        (offset_changed, same_handlers)
    }

    // Notes that the update in progress changed the content of `id`, which
    // keeps its props, only by its offset.
    fn note_translate_step(&mut self, id: RecordId) {
        let index = id.index();
        let held = self.tree[index].content_rev;
        let update = self.update();
        if let Some(entry) = self.props_id(index) {
            self.props[entry.index()].translate_run.note(held, update);
        }
    }
}
