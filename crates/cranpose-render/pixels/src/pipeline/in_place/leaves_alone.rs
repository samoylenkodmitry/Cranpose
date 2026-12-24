//! Owned leaves that changed alone. Their layer is as the scene pushed it, so
//! each leaf pushes its items over its old ones, and the update walks none of
//! the layer's other children.

use cranpose_render_common::scene_store::SceneStore;

use super::{PushRoot, Rebuild, Repush, RootKind};
use crate::pipeline::{Pushed, push_layer_items};

impl Repush<'_> {
    // Pushes the owned leaves that `alone` names, roots of one layer. A leaf
    // that draws another number or kind of items than before, or of which
    // the scene has no notes any more, pushes its layer.
    #[inline(never)]
    pub(super) fn push_leaves(
        &mut self,
        store: &SceneStore,
        alone: &[PushRoot],
    ) -> Result<(), Rebuild> {
        let Some(&root) = alone.first() else {
            return Ok(());
        };
        if self.push_over_old(store, root, alone) {
            return Ok(());
        }
        let layer = PushRoot {
            kind: RootKind::PushNoted,
            ..root
        };
        self.push_root(store, &layer)
    }

    // Whether each leaf of `alone`, leaves of the layer of `root`, took the
    // place of its old items.
    fn push_over_old(&mut self, store: &SceneStore, root: PushRoot, alone: &[PushRoot]) -> bool {
        let mut rewrite = self.rewrite.take().expect("the update holds its rewrite");
        // A splice before the layer moved the places found for it, and a
        // frame's items lie where its last shift left them.
        if rewrite.shifted()
            || (!self.scene.frames.is_empty()
                && (self.scene.frames)
                    .position(store.record_ref(root.record))
                    .is_some())
        {
            *self.rewrite = Some(rewrite);
            return false;
        }
        let layer = store.layer(root.record);
        let culled = self.scene.culled;
        let passed = root.parent.and_then(|at| self.scene.passed_down.get(at));
        let inherited = self.inherited(passed);
        let context = self.context(passed, &inherited);
        rewrite.start_leaves();
        self.scene.rewrite = Some(rewrite);
        push_layer_items(
            layer,
            self.scene,
            &context,
            Pushed::Leaves(alone),
            (root.place, None),
            &mut None,
        );
        let mut rewrite = (self.scene.rewrite.take()).expect("the rewrite started above");
        let fits = rewrite.end_leaves() == alone.len();
        *self.rewrite = Some(rewrite);
        if fits {
            // The scene holds the layer as the store does once the update
            // ends.
            self.scene.subtrees[root.place].changes = layer.changes();
            self.note_cut(store, root.record, culled);
        }
        fits
    }
}
