use accesskit_atspi_common::{FullNodeId, NodeIdOrRoot};

use crate::dbus::ObjectPath;

pub(super) const ROOT: &str = "/org/a11y/atspi/accessible/root";
pub(super) const CACHE: &str = "/org/a11y/atspi/cache";
const NODES: &str = "/org/a11y/atspi/accessible";
const NULL: &str = "/org/a11y/atspi/null";

// The bus name of an app and the path of one of its objects.
pub(super) type Reference = (String, ObjectPath);

pub(super) fn no_object() -> Reference {
    (String::new(), ObjectPath::fixed(NULL))
}

// An object of this app: the app itself or a node of a window's tree.
#[derive(Clone, Copy)]
pub(super) enum ObjectId {
    Root,
    Node { window: usize, node: FullNodeId },
}

impl ObjectId {
    pub(super) const fn in_window(window: usize, id: NodeIdOrRoot) -> Self {
        match id {
            NodeIdOrRoot::Root => Self::Root,
            NodeIdOrRoot::Node(node) => Self::Node { window, node },
        }
    }

    pub(super) fn path(self) -> ObjectPath {
        match self {
            Self::Root => ObjectPath::fixed(ROOT),
            Self::Node { window, node } => node_path((window, node.into())),
        }
    }

    pub(super) fn at(self, bus_name: &str) -> Reference {
        (bus_name.to_owned(), self.path())
    }
}

pub(super) type NodeKey = (usize, u128);

pub(super) fn node_path((window, node): NodeKey) -> ObjectPath {
    ObjectPath(format!("{NODES}/{window}/{node}").into())
}

pub(super) fn node_key(path: &str) -> Option<NodeKey> {
    let (window, node) = path
        .strip_prefix(NODES)?
        .strip_prefix('/')?
        .split_once('/')?;
    Some((window.parse().ok()?, node.parse().ok()?))
}
