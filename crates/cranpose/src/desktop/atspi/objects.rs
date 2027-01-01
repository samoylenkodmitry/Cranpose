use std::sync::{Mutex, MutexGuard, PoisonError};

use accesskit_atspi_common::{FullNodeId, PlatformNode, PlatformRoot};
use cranpose_core::collections::map::HashMap;

use super::{
    interfaces::{self, ServedNode},
    object_id::{CACHE, NodeKey, ROOT, Reference, node_key, node_path},
    root_interfaces::{APPLICATION, CACHE_ITEMS, ROOT_ACCESSIBLE},
};
use crate::dbus::{Message, Refusal, answer, answer_above, refused};

pub(super) struct Objects {
    pub(super) bus_name: String,
    // The object of the desktop, whose child the app is.
    pub(super) desktop: Reference,
    pub(super) root: PlatformRoot,
    nodes: Mutex<HashMap<NodeKey, PlatformNode>>,
}

impl Objects {
    pub(super) fn new(bus_name: String, desktop: Reference, root: PlatformRoot) -> Self {
        Self {
            bus_name,
            desktop,
            root,
            nodes: Mutex::default(),
        }
    }

    pub(super) fn add(&self, node: PlatformNode) {
        let key = (node.adapter_id(), node.id().into());
        self.nodes().insert(key, node);
    }

    pub(super) fn remove(&self, window: usize, node: FullNodeId) {
        self.nodes().remove(&(window, node.into()));
    }

    // Held for one look only: a node asks its tree, which another thread may
    // hold while it adds nodes here.
    fn nodes(&self) -> MutexGuard<'_, HashMap<NodeKey, PlatformNode>> {
        self.nodes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn node(&self, key: NodeKey) -> Option<PlatformNode> {
        self.nodes().get(&key).cloned()
    }

    pub(super) fn reply(&self, call: &Message) -> Message {
        let path = call.path.as_deref().unwrap_or_default();
        if path == ROOT {
            return answer(call, self, &[&APPLICATION, &ROOT_ACCESSIBLE]);
        }
        if path == CACHE {
            return answer(call, self, &[&CACHE_ITEMS]);
        }
        let Some(key) = node_key(path) else {
            let nodes: Vec<_> = self.nodes().keys().copied().map(node_path).collect();
            let nodes = nodes.iter().map(|path| path.0.as_ref());
            return answer_above(call, nodes.chain([ROOT, CACHE]));
        };
        let Some(node) = self.node(key) else {
            return refused(call, &Refusal::unknown_object(path));
        };
        let node = ServedNode::new(node, &self.bus_name);
        answer(call, &node, &interfaces::of(&node))
    }
}
