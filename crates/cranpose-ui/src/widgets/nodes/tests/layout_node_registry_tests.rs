use cranpose_core::NodeId;
use cranpose_foundation::NodeCapabilities;

use super::LayoutNodeRegistryState;
use crate::{Modifier, ModifierLocalKey, widgets::nodes::LayoutNode};

fn provider_node(key: &ModifierLocalKey<u32>, value: u32) -> LayoutNode {
    let mut node = LayoutNode::new_virtual();
    node.set_modifier(Modifier::empty().modifier_local_provider(key.clone(), move || value));
    node
}

fn resolve_u32(
    registry: &LayoutNodeRegistryState,
    start: NodeId,
    key: &ModifierLocalKey<u32>,
) -> Option<u32> {
    let token = key.token();
    registry
        .resolve_modifier_local_from_parent_chain(Some(start), &token)
        .and_then(|resolved| resolved.value().downcast_ref::<u32>().copied())
}

#[test]
fn overflow_parent_resolves_reparents_to_inline_and_clears_on_unregister() {
    let key = ModifierLocalKey::new(|| 0u32);
    let registry = LayoutNodeRegistryState::new();

    // First parent ID that spills out of the 4-byte inline `RegisteredParent` encoding.
    let high_parent_id = NodeId((u32::MAX - 2) as usize);
    let low_parent_id = NodeId(1);
    let child_id = NodeId(2);

    let high_parent = provider_node(&key, 42);
    let low_parent = provider_node(&key, 7);
    let child = LayoutNode::new_virtual();
    child.set_parent(high_parent_id);

    registry.register(high_parent_id, &high_parent);
    registry.register(low_parent_id, &low_parent);
    registry.register(child_id, &child);

    assert_eq!(
        resolve_u32(&registry, child_id, &key),
        Some(42),
        "child with overflow parent ID resolves ancestor local through overflow table"
    );

    // Reparenting to an inline parent ID must resolve the new parent and remove the overflow entry.
    registry.update_entry(
        child_id,
        Some(low_parent_id),
        NodeCapabilities::empty(),
        None,
    );
    assert_eq!(
        resolve_u32(&registry, child_id, &key),
        Some(7),
        "reparenting to a low parent ID resolves the low parent"
    );
    assert!(!registry.has_overflow_parents.get());
    assert!(registry.overflow_parents.borrow().is_empty());

    // Moving back to an overflow parent and unregistering clears both inline and overflow entries.
    registry.update_entry(
        child_id,
        Some(high_parent_id),
        NodeCapabilities::empty(),
        None,
    );
    assert_eq!(resolve_u32(&registry, child_id, &key), Some(42));

    registry.unregister(child_id);
    assert_eq!(
        resolve_u32(&registry, child_id, &key),
        None,
        "unregistered child no longer resolves through its former overflow parent"
    );
    assert!(!registry.has_overflow_parents.get());
    assert!(registry.overflow_parents.borrow().is_empty());

    registry.unregister(low_parent_id);
    registry.unregister(high_parent_id);
}
