use std::{cell::RefCell, rc::Rc};

use smallvec::SmallVec;

use super::{
    ModifierNode, NodeCapabilities, SemanticsConfiguration, SemanticsNode, SemanticsReach, SlabNode,
};

#[derive(Default)]
enum SemanticsSourcesInner {
    #[default]
    Empty,
    OneSlab(SlabNode),
    Many(SmallVec<[Rc<RefCell<dyn ModifierNode>>; 2]>),
}

/// The modifier nodes that report the semantics of one layout node, held
/// apart from the chain that lists them
/// ([`ModifierNodeChain::semantics_sources`](super::ModifierNodeChain::semantics_sources)).
///
/// What they report comes from closures of the app. A caller that borrows the
/// node tree takes the sources, ends the borrow and asks them then, so that a
/// closure can read the tree itself.
#[derive(Default)]
pub struct SemanticsSources(SemanticsSourcesInner);

impl SemanticsSources {
    // Keeps `node` when it, or a node to which it delegates, reports semantics.
    pub(super) fn add(&mut self, node: &Rc<RefCell<dyn ModifierNode>>) {
        if !reports_semantics(&*node.borrow()) {
            return;
        }
        match &mut self.0 {
            SemanticsSourcesInner::Many(nodes) => nodes.push(Rc::clone(node)),
            SemanticsSourcesInner::Empty => {
                let mut nodes = SmallVec::new();
                nodes.push(Rc::clone(node));
                self.0 = SemanticsSourcesInner::Many(nodes);
            }
            SemanticsSourcesInner::OneSlab(slab) => {
                let mut nodes = SmallVec::new();
                nodes.push(slab.promote_to_rc());
                nodes.push(Rc::clone(node));
                self.0 = SemanticsSourcesInner::Many(nodes);
            }
        }
    }

    // Keeps `slab` when it, or a node to which it delegates, reports semantics.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn add_slab(&mut self, slab: &SlabNode) {
        if reports_semantics(&*slab.cell().borrow()) {
            self.0 = SemanticsSourcesInner::OneSlab(slab.clone());
        }
    }

    /// Whether no node reports semantics.
    pub fn is_empty(&self) -> bool {
        matches!(self.0, SemanticsSourcesInner::Empty)
    }

    /// Merges into `config` what each node reports, and each delegate after
    /// the node that holds it. Returns whether any of them reports semantics.
    pub fn merge_into(&self, config: &mut SemanticsConfiguration) -> bool {
        let mut merged = false;
        self.for_each(&mut |node| {
            node.merge_semantics(config);
            merged = true;
        });
        merged
    }

    /// What the nodes report together, or `None` when none reports semantics.
    pub fn configuration(&self) -> Option<SemanticsConfiguration> {
        if self.is_empty() {
            return None;
        }
        let mut config = SemanticsConfiguration::default();
        self.merge_into(&mut config).then_some(config)
    }

    /// Every flag that one of the nodes sets.
    pub fn reach(&self) -> SemanticsReach {
        let mut reach = SemanticsReach::default();
        self.for_each(&mut |node| reach = reach.union(node.reach()));
        reach
    }

    fn for_each(&self, visit: &mut dyn FnMut(&dyn SemanticsNode)) {
        match &self.0 {
            SemanticsSourcesInner::Empty => {}
            SemanticsSourcesInner::OneSlab(slab) => {
                visit_semantics(&*slab.cell().borrow(), visit);
            }
            SemanticsSourcesInner::Many(nodes) => {
                for node in nodes {
                    visit_semantics(&*node.borrow(), visit);
                }
            }
        }
    }
}

fn reports_semantics(node: &dyn ModifierNode) -> bool {
    let mut reports = node
        .node_state()
        .capabilities()
        .contains(NodeCapabilities::SEMANTICS);
    node.for_each_delegate(&mut |delegate| reports |= reports_semantics(delegate));
    reports
}

fn visit_semantics(node: &dyn ModifierNode, visit: &mut dyn FnMut(&dyn SemanticsNode)) {
    if let Some(semantics) = node.as_semantics_node() {
        visit(semantics);
    }
    node.for_each_delegate(&mut |delegate| visit_semantics(delegate, visit));
}
