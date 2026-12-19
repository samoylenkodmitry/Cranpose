//! What a screen reader asked the app to do since the frame loop last looked,
//! as the virtual view ids of the published accessibility tree.

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;

use crate::accessibility::{self, AccessibilitySnapshot};

pub(crate) struct ReaderRequests {
    pub(crate) activations: Vec<i32>,
    pub(crate) custom_actions: Vec<(i32, usize)>,
    // The views the reader put its cursor on.
    pub(crate) focus: Vec<i32>,
    // Values for adjustable controls.
    pub(crate) values: Vec<(i32, f32)>,
    // Text the reader or a voice tool handed to text fields.
    pub(crate) texts: Vec<(i32, String)>,
    // Selections for text fields, the two ends in UTF-16 units, the anchor
    // first.
    pub(crate) selections: Vec<(i32, usize, usize)>,
    // Containers to page, and whether forward.
    pub(crate) scrolls: Vec<(i32, bool)>,
    // Rows a list was asked for by number, counted from zero.
    pub(crate) jumps: Vec<(i32, usize)>,
    // Controls to open or to close.
    pub(crate) expansions: Vec<(i32, bool)>,
    pub(crate) dismissals: Vec<i32>,
    pub(crate) long_clicks: Vec<i32>,
}

impl ReaderRequests {
    pub(crate) const fn new() -> Self {
        Self {
            activations: Vec::new(),
            custom_actions: Vec::new(),
            focus: Vec::new(),
            values: Vec::new(),
            texts: Vec::new(),
            selections: Vec::new(),
            scrolls: Vec::new(),
            jumps: Vec::new(),
            expansions: Vec::new(),
            dismissals: Vec::new(),
            long_clicks: Vec::new(),
        }
    }

    // Takes what the reader asked for since the last take and runs it on
    // `shell`, each request resolved against `elements`, the tree the reader
    // saw. An action that changes a control resolves it against the live
    // semantics tree, so a stale published tree cannot move the wrong one.
    pub(crate) fn take_and_perform(
        &mut self,
        shell: &mut AppShell<WgpuRenderer>,
        elements: &AccessibilitySnapshot,
    ) {
        if !super::accessibility::take_reader_requests(self) {
            return;
        }
        self.activate(shell, elements);
        self.set_values(shell, elements);
        self.page_and_toggle(shell, elements);
    }

    fn activate(&mut self, shell: &mut AppShell<WgpuRenderer>, elements: &AccessibilitySnapshot) {
        for virtual_id in self.activations.drain(..) {
            if let Some((node_id, canvas_key)) = elements.identity(virtual_id) {
                shell.accessibility_activate(node_id, canvas_key);
            }
        }
        for (virtual_id, action_index) in self.custom_actions.drain(..) {
            if let Some((node_id, canvas_key)) = elements.identity(virtual_id) {
                accessibility::run_reader_action(shell, |root| {
                    accessibility::perform_custom_action(root, node_id, canvas_key, action_index)
                });
            }
        }
        for virtual_id in self.focus.drain(..) {
            if let Some((node_id, _)) = elements.identity(virtual_id) {
                shell.accessibility_reveal(node_id);
            }
        }
    }

    fn set_values(&mut self, shell: &mut AppShell<WgpuRenderer>, elements: &AccessibilitySnapshot) {
        for (virtual_id, value) in self.values.drain(..) {
            if let Some((node_id, _)) = elements.identity(virtual_id) {
                accessibility::run_reader_action(shell, |root| {
                    accessibility::set_progress(root, node_id, value)
                });
            }
        }
        for (virtual_id, text) in self.texts.drain(..) {
            if let Some((node_id, _)) = elements.identity(virtual_id) {
                accessibility::run_reader_action(shell, |root| {
                    accessibility::set_text(root, node_id, &text)
                });
            }
        }
        for (virtual_id, start, end) in self.selections.drain(..) {
            if let Some((node_id, _)) = elements.identity(virtual_id) {
                accessibility::run_reader_action(shell, |root| {
                    accessibility::set_text_selection_utf16(root, node_id, start, end)
                });
            }
        }
    }

    fn page_and_toggle(
        &mut self,
        shell: &mut AppShell<WgpuRenderer>,
        elements: &AccessibilitySnapshot,
    ) {
        for (virtual_id, forward) in self.scrolls.drain(..) {
            if let Some(element) = elements.element(virtual_id) {
                let (dx, dy) = accessibility::page_delta(element, forward);
                let node_id = element.node_id;
                accessibility::run_reader_action(shell, |root| {
                    accessibility::scroll_by(root, node_id, dx, dy)
                });
            }
        }
        for (virtual_id, index) in self.jumps.drain(..) {
            if let Some((node_id, _)) = elements.identity(virtual_id) {
                accessibility::run_reader_action(shell, |root| {
                    accessibility::scroll_to_index(root, node_id, index)
                });
            }
        }
        for (virtual_id, open) in self.expansions.drain(..) {
            if let Some((node_id, _)) = elements.identity(virtual_id) {
                accessibility::run_reader_action(shell, |root| {
                    accessibility::set_expanded(root, node_id, open)
                });
            }
        }
        for virtual_id in self.dismissals.drain(..) {
            if let Some((node_id, _)) = elements.identity(virtual_id) {
                accessibility::run_reader_action(shell, |root| {
                    accessibility::dismiss(root, node_id)
                });
            }
        }
        for virtual_id in self.long_clicks.drain(..) {
            if let Some((node_id, _)) = elements.identity(virtual_id) {
                accessibility::run_reader_action(shell, |root| {
                    accessibility::long_click(root, node_id)
                });
            }
        }
    }
}
