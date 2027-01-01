use std::fmt::Debug;

use cranpose_app_shell::AppShell;
use cranpose_core::NodeId;
use cranpose_render_common::Renderer;
use web_time::Instant;

use super::{AccessibilityElement, AccessibilitySnapshot, snapshot_if_changed};
use crate::accessibility_publish_policy::AccessibilityPublishPolicy;

// What a bridge last saw of the app, which says whether its next elements
// are due.
#[derive(Default)]
pub(crate) struct TreeWatch {
    revision: Option<u64>,
    focus: Option<NodeId>,
    edits: u64,
    at_once: bool,
}

impl TreeWatch {
    pub(crate) fn forget(&mut self) {
        self.revision = None;
    }

    // The next look waits for no interval: what changed has to go out now.
    pub(crate) fn look_at_once(&mut self) {
        self.at_once = true;
    }

    pub(crate) fn elements_due<R>(
        &mut self,
        shell: &mut AppShell<R>,
        policy: &mut AccessibilityPublishPolicy,
        now: Instant,
        published: &mut AccessibilitySnapshot,
    ) -> Option<Vec<AccessibilityElement>>
    where
        R: Renderer,
        R::Error: Debug,
    {
        let revision = shell.semantics_snapshot_revision();
        if !self.due(shell, policy, now, revision) {
            return None;
        }
        snapshot_if_changed(shell, &mut self.revision, published)
    }

    // The focused control alone, for a bridge whose tree nobody reads yet.
    #[cfg(any(test, all(feature = "android", target_os = "android")))]
    pub(crate) fn focused_due<R>(
        &mut self,
        shell: &mut AppShell<R>,
        policy: &mut AccessibilityPublishPolicy,
        now: Instant,
    ) -> Option<Vec<AccessibilityElement>>
    where
        R: Renderer,
        R::Error: Debug,
    {
        let revision = shell.unread_semantics_revision();
        if !self.due(shell, policy, now, revision) {
            return None;
        }
        self.revision = Some(revision);
        Some(super::focused_elements(shell))
    }

    fn due<R>(
        &mut self,
        shell: &AppShell<R>,
        policy: &mut AccessibilityPublishPolicy,
        now: Instant,
        revision: u64,
    ) -> bool
    where
        R: Renderer,
        R::Error: Debug,
    {
        let (focus, edits) = shell.app_context().enter(|| {
            (
                cranpose_ui::active_focus_target(),
                cranpose_ui::text_field_focus::edit_count(),
            )
        });
        let at_once =
            std::mem::take(&mut self.at_once) || focus != self.focus || edits != self.edits;
        let changed = self.revision != Some(revision);
        if !policy.try_publish_change(now, changed, at_once) {
            return false;
        }
        self.focus = focus;
        self.edits = edits;
        true
    }
}
