// The children a subcompose node placed in its last layout, in the order of
// their placement.

use std::rc::Rc;

use cranpose_core::NodeId;

#[derive(Default)]
pub(super) struct LastPlacements(Rc<Vec<NodeId>>);

impl LastPlacements {
    pub(super) fn children(&self) -> Rc<Vec<NodeId>> {
        Rc::clone(&self.0)
    }

    // Whether `children` differ from the ones it held.
    pub(super) fn replace(&mut self, children: impl IntoIterator<Item = NodeId>) -> bool {
        let mut children = children.into_iter();
        let mut kept = 0usize;
        let mut first_change = None;
        for child in children.by_ref() {
            if self.0.get(kept) != Some(&child) {
                first_change = Some(child);
                break;
            }
            kept += 1;
        }
        if let Some(child) = first_change {
            // From the first child that differs on, the list is written anew.
            let placements = Rc::make_mut(&mut self.0);
            placements.truncate(kept);
            placements.push(child);
            placements.extend(children);
            true
        } else if self.0.len() > kept {
            Rc::make_mut(&mut self.0).truncate(kept);
            true
        } else {
            false
        }
    }

    // Lists a child placed more than once at its last place alone: a node
    // that the scene drew twice would leave it twice.
    pub(super) fn keep_last(&mut self) {
        let children = Rc::make_mut(&mut self.0);
        let mut places: Vec<(NodeId, usize)> = children.iter().copied().zip(0..).collect();
        places.sort_unstable_by(|a, b| b.cmp(a));
        places.dedup_by_key(|&mut (child, _)| child);
        places.sort_unstable_by_key(|&(_, place)| place);
        children.clear();
        children.extend(places.iter().map(|&(child, _)| child));
    }
}
