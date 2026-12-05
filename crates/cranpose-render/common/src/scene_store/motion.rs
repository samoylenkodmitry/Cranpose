// In-place updates of inherited motion across retained records: a scroll start
// or stop flips the motion flags on records whose effective motion changes
// without discarding their draws, stopping at subtrees whose own motion keeps
// their effective state unchanged.

use cranpose_core::RecordId;

use super::{RecordFlags, SceneStore};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MotionState {
    Settled,
    Animated,
}

impl MotionState {
    #[inline]
    pub(crate) fn is_animated(self) -> bool {
        self == Self::Animated
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SceneStore {
    // Updates `id`'s own and inherited motion flags in place and propagates any
    // effective motion change to its retained descendants.
    pub(crate) fn set_motion_context(
        &mut self,
        id: RecordId,
        own: MotionState,
        inherited: MotionState,
    ) {
        let index = id.index();
        let current = self.tree[index].flags;
        let effective = if own.is_animated() || inherited.is_animated() {
            MotionState::Animated
        } else {
            MotionState::Settled
        };
        let updated = with_motion_flag(current, RecordFlags::OWN_MOTION_ANIMATED, own);
        let updated = with_motion_flag(updated, RecordFlags::MOTION_ANIMATED, effective);
        if updated == current {
            return;
        }
        self.tree[index].flags = updated;
        if effective.is_animated() != current.contains(RecordFlags::MOTION_ANIMATED) {
            #[cfg(feature = "window-damage")]
            super::facts::forget_children(self, index);
            self.note_property_change(id);
            self.propagate_inherited_motion(id, effective);
        }
    }

    // Propagates `inherited` motion across retained descendants of `parent`,
    // pruning any subtree whose effective motion stays the same.
    pub(crate) fn propagate_inherited_motion(&mut self, parent: RecordId, inherited: MotionState) {
        let inherited_animated = inherited.is_animated();
        let span = self.tree[parent.index()].items;
        for position in 0..span.len() {
            let Some(child) = self.items.span(span)[position].as_child() else {
                continue;
            };
            let index = child.index();
            let current = self.tree[index].flags;
            let effective =
                if inherited_animated || current.contains(RecordFlags::OWN_MOTION_ANIMATED) {
                    MotionState::Animated
                } else {
                    MotionState::Settled
                };
            if effective.is_animated() == current.contains(RecordFlags::MOTION_ANIMATED) {
                continue;
            }
            self.tree[index].flags =
                with_motion_flag(current, RecordFlags::MOTION_ANIMATED, effective);
            #[cfg(feature = "window-damage")]
            super::facts::forget_children(self, index);
            self.note_property_change(child);
            self.propagate_inherited_motion(child, effective);
        }
    }
}

#[inline]
fn with_motion_flag(flags: RecordFlags, bit: RecordFlags, state: MotionState) -> RecordFlags {
    match state {
        MotionState::Animated => flags.with(bit),
        MotionState::Settled => flags.without(bit),
    }
}
