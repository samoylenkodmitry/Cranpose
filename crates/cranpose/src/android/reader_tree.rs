//! What the platform's accessibility services hold of the app's screen.
//!
//! A service is on for days and reads now and then, or never. Until it reads,
//! the host holds the focused control alone, for the events that a service
//! waits for, and learns that the screen changed. The first read makes the app
//! build its whole tree, which then follows the screen.

use std::fmt::Debug;

use cranpose_app_shell::AppShell;
use cranpose_render_common::Renderer;
use cranpose_ui::Announcement;
use web_time::Instant;

use super::accessibility_wire::{AccessibilityUpdate, AccessibilityWire, WindowPixels};
use crate::{
    accessibility::{
        self, AccessibilityElement, AccessibilityIdentityError, AccessibilitySnapshot,
    },
    accessibility_publish_policy::AccessibilityPublishPolicy,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reader {
    None,
    // A service that may never read the screen.
    Service,
    // A service that follows the person's finger over the screen: it wants
    // the tree before it asks.
    TouchExplorer,
}

// What the host reported since the last look.
#[derive(Clone, Copy, Default)]
pub(crate) struct HostNews {
    // A service read what the host holds, or acted on it.
    pub(crate) read: bool,
    // A service read, and the host has no whole tree to answer from.
    pub(crate) asked: bool,
    // The host lost controls that the app sent.
    pub(crate) lost: bool,
}

// How much of the tree an update holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    Focused,
    Whole,
}

#[derive(Default)]
pub(crate) struct Due {
    pub(crate) update: Option<(Reach, AccessibilityUpdate)>,
    pub(crate) announcements: Vec<Announcement>,
}

pub(crate) struct ReaderTree {
    published: AccessibilitySnapshot,
    wire: AccessibilityWire,
    watch: accessibility::TreeWatch,
    policy: AccessibilityPublishPolicy,
    reach: Reach,
    // Whether a service asked for the tree since it was switched on.
    wanted: bool,
}

impl ReaderTree {
    pub(crate) fn new() -> Self {
        Self {
            published: AccessibilitySnapshot::default(),
            wire: AccessibilityWire::default(),
            watch: accessibility::TreeWatch::default(),
            policy: AccessibilityPublishPolicy::new(),
            reach: Reach::Focused,
            wanted: false,
        }
    }

    // The controls that the host holds, by their virtual ids.
    pub(crate) fn published(&self) -> &AccessibilitySnapshot {
        &self.published
    }

    pub(crate) fn wake_deadline(&self) -> Option<Instant> {
        self.policy.wake_deadline()
    }

    // What the host and the person have to learn at `now`.
    pub(crate) fn due<R>(
        &mut self,
        shell: &mut AppShell<R>,
        window: WindowPixels,
        now: Instant,
        reader: Reader,
        news: HostNews,
    ) -> Result<Due, AccessibilityIdentityError>
    where
        R: Renderer,
        R::Error: Debug,
    {
        self.take_in(now, reader, news);
        shell.set_semantics_enabled(self.wanted);
        if reader == Reader::None {
            return Ok(Due::default());
        }
        let before = self.reach;
        // An app that composed nothing yet has no tree to give.
        let hands_over = (news.asked || self.wanted && before == Reach::Focused)
            && shell.semantics_tree().is_some();
        if hands_over {
            self.reach = Reach::Whole;
            self.watch.forget();
        }
        let sends_all = hands_over || news.lost;
        if sends_all {
            self.watch.look_at_once();
        }
        // The change alone is news to a service that holds no tree, whatever
        // the focused control says.
        let sends_same = sends_all || self.reach == Reach::Focused;
        let Some(elements) = self
            .elements(shell, now)
            .and_then(|elements| self.published.changed(elements, sends_same))
        else {
            return Ok(Due::default());
        };
        // The first whole tree is all news, as a first snapshot is: nothing of
        // it is read out.
        let announcements = match before {
            Reach::Whole => self.announcements(&elements),
            Reach::Focused => Vec::new(),
        };
        let update = self.wire.publish(&mut self.published, elements, window)?;
        if self.reach == Reach::Whole && !hands_over && update.is_empty() {
            return Ok(Due {
                update: None,
                announcements,
            });
        }
        // A service other than a screen reader may never read the tree, as a
        // phone automation service does not: its trees publish less often
        // while they go unread, and at the publish interval again once it
        // reads one.
        self.policy.published(reader != Reader::TouchExplorer);
        Ok(Due {
            update: Some((self.reach, update)),
            announcements,
        })
    }

    fn take_in(&mut self, now: Instant, reader: Reader, news: HostNews) {
        // A host that asks may be a new one, which holds nothing.
        if news.lost || news.asked {
            self.wire.forget();
            self.watch.forget();
        }
        if self.policy.update_enabled(reader != Reader::None) {
            self.watch.forget();
            self.reach = Reach::Focused;
        }
        let uses = news.read || news.asked;
        if uses {
            self.policy.note_read(now);
        }
        self.wanted = match reader {
            Reader::None => false,
            Reader::Service => self.wanted || uses,
            Reader::TouchExplorer => true,
        };
    }

    fn elements<R>(
        &mut self,
        shell: &mut AppShell<R>,
        now: Instant,
    ) -> Option<Vec<AccessibilityElement>>
    where
        R: Renderer,
        R::Error: Debug,
    {
        match self.reach {
            Reach::Focused => self.watch.focused_due(shell, &mut self.policy, now),
            Reach::Whole => {
                self.watch
                    .elements_due(shell, &mut self.policy, now, &mut self.published)
            }
        }
    }

    fn announcements(&self, elements: &[AccessibilityElement]) -> Vec<Announcement> {
        let before = &self.published.elements;
        let mut announcements = accessibility::live_region_announcements(before, elements);
        announcements.extend(accessibility::pane_title_announcements(before, elements));
        announcements
    }
}

#[cfg(test)]
#[path = "tests/reader_tree_tests.rs"]
mod tests;
