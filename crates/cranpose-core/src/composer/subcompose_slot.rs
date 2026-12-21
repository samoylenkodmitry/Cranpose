//! The pass that composes a subcomposition's slot where the subcomposition
//! runs.

use std::rc::Rc;

use super::{
    CapturedCompositionContext, Composer, ComposerCore, ComposerParts, ComposerRuntimeState,
    InitialParentFrame, SubcomposeFrame, SubcomposeStackGuard, detach, recycle_commands,
    take_subcompose_frame,
};
use crate::{
    ApplierHost, ApplyBatchContext, CommandQueue, NodeError, NodeId, RecomposeScope, RuntimeHandle,
    SlotsHost, composer_context, composition_locals::LocalStackSnapshot,
    slots_host::SlotPassOutcome,
};

#[derive(Clone, Copy)]
pub(super) struct SubcomposeSite<'a> {
    pub(super) applier: &'a Rc<dyn ApplierHost>,
    pub(super) runtime: &'a RuntimeHandle,
    pub(super) phase: crate::Phase,
    pub(super) locals_changed: bool,
}

impl SubcomposeSite<'_> {
    pub(super) fn spin_up_core(
        self,
        shared_state: Rc<ComposerRuntimeState>,
        slots: &Rc<SlotsHost>,
        root: Option<NodeId>,
        locals: LocalStackSnapshot,
    ) -> Rc<ComposerCore> {
        let core = Rc::new(ComposerCore::new(ComposerParts {
            shared_state,
            slots: Rc::clone(slots),
            applier: Rc::clone(self.applier),
            runtime: self.runtime.clone(),
            root,
            initial_parent_frame: InitialParentFrame::RealParent,
        }));
        core.phase.set(self.phase);
        core.locals_changed.set(self.locals_changed);
        let _prev = core.set_local_stack(locals);
        core
    }

    #[inline]
    pub(super) fn flush(
        &self,
        slots: &SlotsHost,
        shared_state: &ComposerRuntimeState,
        mut commands: CommandQueue,
        outcome: SlotPassOutcome,
        side_effects: Vec<Box<dyn FnOnce()>>,
    ) -> Result<(), NodeError> {
        if let Err(err) = commands.apply_batch(&ApplyBatchContext {
            applier_host: self.applier,
            shared_state,
            root_host: slots,
            outside_runtime: None,
        }) {
            slots.abandon_after_apply_failure();
            return Err(err);
        }
        recycle_commands(commands);
        if outcome.compacted() {
            self.applier.compact();
            self.applier.borrow_dyn().clear_recycled_nodes();
        }
        composer_context::without_composer(|| {
            for effect in side_effects {
                effect();
            }
        });
        Ok(())
    }
}

// Subcomposes `f` into `slots` at `site`, with the runtime state the host
// holds or, for a host without one, `fallback_state`'s. See
// `Composer::subcompose_slot_with_context`.
fn prepare_subcompose_core(
    site: SubcomposeSite<'_>,
    fallback_state: impl FnOnce() -> Rc<ComposerRuntimeState>,
    slots: &Rc<SlotsHost>,
    root: Option<NodeId>,
    context: &CapturedCompositionContext,
) -> Result<Rc<ComposerCore>, NodeError> {
    let owner_scope = context
        .owner_scope
        .as_ref()
        .and_then(RecomposeScope::upgrade);
    if let Some(owner_state) = owner_scope
        .as_ref()
        .and_then(RecomposeScope::slots_runtime_state)
        && !owner_state.matches_live_applier(site.applier)
        && owner_state.has_live_applier_host()
    {
        owner_state.try_bind_applier_host(site.applier, "Composer::subcompose_slot")?;
    }
    let shared_state = detach::resolve_fallible_slot_state(
        slots,
        site.applier,
        fallback_state,
        "Composer::subcompose_slot",
    )?;
    let core = site.spin_up_core(shared_state, slots, root, context.locals.clone());
    *core.subcomposition_owner_scope.borrow_mut() = owner_scope;
    Ok(core)
}

pub(super) fn subcompose_slot_at<R>(
    site: SubcomposeSite<'_>,
    fallback_state: impl FnOnce() -> Rc<ComposerRuntimeState>,
    slots: &Rc<SlotsHost>,
    root: Option<NodeId>,
    context: &CapturedCompositionContext,
    f: impl FnOnce(&Composer) -> R,
) -> Result<(R, Vec<RecomposeScope>), NodeError> {
    let core = prepare_subcompose_core(site, fallback_state, slots, root, context)?;
    let composer = Composer::from_core(core);
    composer.subcompose_stack().push(SubcomposeFrame::default());
    let mut guard = SubcomposeStackGuard {
        core: composer.clone_core(),
        leaked: false,
    };
    let root_group_key = crate::location_key!();
    // The closure returns no command queue: its result moves out of
    // `install`, and a queue is 248 bytes.
    let (result, outcome) = composer.install(|composer| {
        composer.try_with_slot_host_pass(slots, crate::slot::SlotPassMode::Compose, |composer| {
            let output = composer.with_group(root_group_key, |composer| f(composer));
            if root.is_some() {
                composer.pop_parent();
            }
            output
        })
    })?;
    let commands = composer.take_commands();
    let side_effects = composer.take_side_effects();
    let frame = {
        let frame = take_subcompose_frame(&guard.core, "subcompose_slot");
        guard.leaked = true;
        frame
    };
    site.flush(
        slots,
        &composer.core.shared_state,
        commands,
        outcome,
        side_effects,
    )?;
    Ok((result, frame.scopes))
}

// The runtime state of a slot that a measure composes: the state of the
// composition that composed the slot's owner, so pausable content in the
// slot waits on that composition's frame budget and resumes in its passes;
// for an owner that left, a new state bound to `applier`.
pub(super) fn measure_slot_state(
    applier: &Rc<dyn ApplierHost>,
    context: &CapturedCompositionContext,
) -> Rc<ComposerRuntimeState> {
    context
        .owner_scope
        .as_ref()
        .and_then(RecomposeScope::upgrade)
        .and_then(|owner| owner.slots_runtime_state())
        .unwrap_or_else(|| {
            let state = Rc::new(ComposerRuntimeState::default());
            if let Err(err) =
                state.try_bind_applier_host(applier, "Composer::subcompose_measure_slot")
            {
                log::error!("failed to bind fresh measure slot state: {err}");
            }
            state
        })
}

pub(super) fn subcompose_measure_slot<A: crate::Applier + 'static, R>(
    applier: &crate::ApplierHandle<A>,
    runtime: &RuntimeHandle,
    slots: &Rc<SlotsHost>,
    root: NodeId,
    context: &CapturedCompositionContext,
    f: impl FnOnce(&Composer) -> R,
) -> Result<(R, Vec<RecomposeScope>), NodeError> {
    let host = applier.as_dyn_host();
    let site = SubcomposeSite {
        applier: &host,
        runtime,
        phase: crate::Phase::Measure,
        locals_changed: false,
    };
    let new_state = || measure_slot_state(&host, context);
    subcompose_slot_at(site, new_state, slots, Some(root), context, f)
}
