use crate::{Composer, slot::GroupStartKind};

// What an open group changes for what composes in it, a bit for each. Every
// group opens and closes with it.
#[derive(Clone, Copy)]
pub(super) struct BelowGroup(u8);

impl BelowGroup {
    // It composes reused content, under which every group runs its body.
    const FORCES_CONTENT: u8 = 1;
    // It changed its place or came back: the nodes that stay in it take their
    // places in the parent again.
    const MOVED: u8 = 2;

    #[inline]
    pub(super) fn of(kind: GroupStartKind) -> Self {
        let moved = matches!(kind, GroupStartKind::Moved | GroupStartKind::Restored);
        Self(u8::from(moved) * Self::MOVED)
    }

    #[inline]
    pub(super) fn force_content(&mut self) {
        self.0 |= Self::FORCES_CONTENT;
    }

    fn count(self, bit: u8) -> u32 {
        u32::from(self.0 & bit > 0)
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl Composer {
    #[inline]
    pub(super) fn enter_below(&self, below: BelowGroup) {
        if below.0 > 0 {
            self.count_changed_group(below);
        }
    }

    #[inline]
    pub(super) fn leave_below(&self, below: BelowGroup) {
        if below.0 > 0 {
            self.discount_changed_group(below);
        }
    }

    #[cold]
    #[inline(never)]
    fn count_changed_group(&self, below: BelowGroup) {
        let reused = &self.core.reused_depth;
        reused.set(reused.get() + below.count(BelowGroup::FORCES_CONTENT));
        if (below.0 & BelowGroup::MOVED) != 0 {
            self.core.branch_folds.enter_moved();
        }
    }

    #[cold]
    #[inline(never)]
    fn discount_changed_group(&self, below: BelowGroup) {
        let reused = &self.core.reused_depth;
        reused.set(
            reused
                .get()
                .saturating_sub(below.count(BelowGroup::FORCES_CONTENT)),
        );
        if (below.0 & BelowGroup::MOVED) != 0 {
            self.core.branch_folds.leave_moved();
        }
    }
}
