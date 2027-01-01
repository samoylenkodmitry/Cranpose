use super::*;

#[test]
fn reader_reveal_rejects_hidden_and_disabled_ancestors_or_targets() {
    for blocked_target in [false, true] {
        for hidden in [false, true] {
            let target = SemanticsNode {
                node_id: NodeId(2),
                ..Default::default()
            };
            let mut root = SemanticsNode {
                node_id: NodeId(1),
                children: vec![target],
                ..Default::default()
            };
            assert_eq!(scroll_ancestors(&root, NodeId(2)), Some(Vec::new()));
            let blocked = if blocked_target {
                &mut root.children[0]
            } else {
                &mut root
            };
            blocked.hidden = hidden;
            blocked.enabled = hidden;
            assert_eq!(scroll_ancestors(&root, NodeId(2)), None);
        }
    }
}
