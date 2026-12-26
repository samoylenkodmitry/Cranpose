// The children a subcompose node placed in its last layout, in the order of
// their placement.

use std::cmp::Ordering;
use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_ui_graphics::shared_sort::sort_positions;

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
        let mut places: Vec<usize> = (0..children.len()).collect();
        sort_positions(&mut places, &mut |a, b| children[a].cmp(&children[b]));
        places.dedup_by(|later, kept| {
            let same = children[*later] == children[*kept];
            if same {
                *kept = *later;
            }
            same
        });
        sort_positions(&mut places, &mut |_, _| Ordering::Equal);
        for (to, &from) in places.iter().enumerate() {
            children[to] = children[from];
        }
        children.truncate(places.len());
    }
}
