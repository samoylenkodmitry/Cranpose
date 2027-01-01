#[cfg(any(test, debug_assertions))]
mod anchors;
#[cfg(any(test, debug_assertions))]
mod detached;
#[cfg(any(test, debug_assertions))]
mod errors;
#[cfg(any(test, debug_assertions))]
mod groups;
#[cfg(any(test, debug_assertions))]
mod nodes;
#[cfg(any(test, debug_assertions))]
mod payloads;
#[cfg(any(test, debug_assertions))]
mod scopes;
#[cfg(any(test, debug_assertions))]
mod writer;

#[cfg(any(test, debug_assertions))]
pub(crate) use errors::{SlotInvariantError, SlotTreeContext};
#[cfg(any(test, debug_assertions))]
use groups::{ActiveSlotTreeChecks, SlotTreeView, validate_slot_tree};

use super::SlotTable;

impl SlotTable {
    #[track_caller]
    pub(crate) fn assert_fast_integrity(&self, context: &'static str) {
        assert_eq!(
            self.anchors.active_len(),
            self.groups.len(),
            "slot table active group anchor count mismatch after {context}"
        );
        assert_eq!(
            self.payload_anchors.active_len(),
            self.payloads.len(),
            "slot table active payload anchor count mismatch after {context}"
        );
    }
}

#[cfg(any(test, debug_assertions))]
impl SlotTable {
    pub(crate) fn debug_verify(&self) {
        if crate::slot::slot_validation_diagnostics_enabled()
            && let Err(err) = self.validate()
        {
            panic!("slot table invariant violation: {err:?}");
        }
    }

    pub(in crate::slot) fn debug_assert_valid_after(&self, operation: &'static str) {
        // A parked insert run holds the records after it until it ends.
        if self.insert_run_is_parked() {
            return;
        }
        if crate::slot::slot_validation_diagnostics_enabled() {
            if let Err(err) = self.validate() {
                panic!("slot table invariant violation after {operation}: {err:?}");
            }
        } else {
            self.assert_fast_integrity(operation);
        }
    }

    pub(crate) fn validate(&self) -> Result<(), SlotInvariantError> {
        self.validate_with_groups(&self.groups)
    }

    pub(super) fn validate_with_groups(
        &self,
        groups: &[super::GroupRecord],
    ) -> Result<(), SlotInvariantError> {
        self.payloads.validate_integrity()?;
        let mut checks = ActiveSlotTreeChecks::new(self);
        validate_slot_tree(
            SlotTreeView {
                tree: SlotTreeContext::Active,
                groups,
                group_side: &self.group_side,
                payloads: self.payloads.places().collect(),
                nodes: self.nodes.places(),
            },
            &mut checks,
        )?;

        anchors::validate_anchor_registry_integrity(self)?;
        anchors::validate_active_group_anchor_count(self)?;
        anchors::validate_active_group_anchor_entries(self)?;
        payloads::validate_payload_anchor_registry_integrity(self)?;
        payloads::validate_payload_anchor_registry_count(self)?;
        payloads::validate_payload_anchor_registry(self)?;

        Ok(())
    }
}
