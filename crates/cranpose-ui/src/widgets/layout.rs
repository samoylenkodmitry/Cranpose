//! Generic Layout widget and SubcomposeLayout

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{NodeId, SlotId};
use cranpose_foundation::NodeCapabilities;
use cranpose_ui_graphics::Size;
use cranpose_ui_layout::{MeasurePolicy, Placement};

use super::{
    held_policy::{StoredMeasurePolicy, held_policy},
    nodes::LayoutNode,
    scopes::BoxWithConstraintsScopeImpl,
};
use crate::{
    composable,
    modifier::Modifier,
    subcompose_layout::{
        Constraints, MeasurePolicy as SubcomposeMeasurePolicy, MeasureResult, SubcomposeLayoutNode,
        SubcomposeLayoutScope, SubcomposeMeasureScope, SubcomposeMeasureScopeImpl,
    },
};

pub(crate) fn caller_modifier_changed(modifier: &Modifier) -> bool {
    cranpose_core::remember(|| RefCell::new(modifier.clone())).with(|last| {
        let changed = *last.borrow() != *modifier;
        if changed {
            *last.borrow_mut() = modifier.clone();
        }
        changed
    })
}

/// The density and layout direction a layout node composes under. A widget
/// reads them once, for its measure policy and its node: each read looks a
/// composition local up.
#[derive(Clone, Copy)]
pub(crate) struct LayoutEnvironment {
    density_px: f32,
    pub(crate) density_id: u16,
    pub(crate) direction: crate::layout_direction::LayoutDirection,
}

const _: () = assert!(
    size_of::<LayoutEnvironment>() == 8,
    "LayoutEnvironment fits in one 64-bit register"
);

impl Default for LayoutEnvironment {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl LayoutEnvironment {
    pub(crate) const DEFAULT: Self = Self {
        density_px: 1.0,
        density_id: crate::density::DEFAULT_DENSITY_ID,
        direction: crate::layout_direction::LayoutDirection::Ltr,
    };

    #[inline]
    pub(crate) const fn from_parts(
        density_px: f32,
        density_id: u16,
        direction: crate::layout_direction::LayoutDirection,
    ) -> Self {
        Self {
            density_px,
            density_id,
            direction,
        }
    }

    #[inline]
    pub(crate) const fn density_px(self) -> f32 {
        self.density_px
    }

    // The density and layout direction in force here, read from the thread's
    // active scale/local-stack cache when no provider overrides them.
    #[inline(never)]
    pub(crate) fn current() -> Self {
        if let Some((stack_id, static_epoch)) = cranpose_core::current_local_stack_stamp() {
            let hit = crate::thread_state::cells(|cells| {
                if cells.cached_layout_env_stack_id.get() == stack_id
                    && cells.cached_layout_env_static_epoch.get() == static_epoch
                {
                    return Some(cells.cached_layout_env.get());
                }
                if stack_id == 0 && cells.active_app_context_id.get() != 0 {
                    return Some(cells.active_default_layout_env.get());
                }
                None
            });
            if let Some(env) = hit {
                return env;
            }
            return Self::current_provided(stack_id, static_epoch);
        }
        Self::current_slow()
    }

    #[cold]
    #[inline(never)]
    fn current_provided(stack_id: u64, static_epoch: u64) -> Self {
        let host_epoch = crate::thread_state::cells(|cells| cells.active_host_scale_epoch.get());
        let (env, cacheable) = Self::read_environment_uncached();
        if cacheable {
            crate::thread_state::cells(|cells| {
                if cells.active_host_scale_epoch.get() == host_epoch {
                    cells.cached_layout_env_stack_id.set(stack_id);
                    cells.cached_layout_env_static_epoch.set(static_epoch);
                    cells.cached_layout_env.set(env);
                }
            });
        }
        env
    }

    #[cold]
    #[inline(never)]
    fn current_slow() -> Self {
        Self::read_environment_uncached().0
    }

    fn read_environment_uncached() -> (Self, bool) {
        crate::thread_state::with_environment(|locals| {
            let density = locals.density.get_or_init(|| {
                cranpose_core::staticCompositionLocalOf(crate::density::Density::from_host)
            });
            let direction = locals.direction.get_or_init(|| {
                cranpose_core::staticCompositionLocalOf(
                    crate::layout_direction::LayoutDirection::default,
                )
            });
            cranpose_core::with_current_composer(|composer| {
                let (density, d_ok) = composer.read_static_composition_local_cached(density);
                let (direction, dir_ok) = composer.read_static_composition_local_cached(direction);
                let density_id = crate::density::intern_density(density);
                (
                    Self::from_parts(density.density(), density_id, direction),
                    d_ok && dir_ok,
                )
            })
        })
    }
}

/// Emits a layout node whose children `measure_policy` measures and places. `content` composes the
/// children. Compose's `Layout`.
/// Like Compose's, it is inline: a state its content reads recomposes the
/// composable that called it.
#[composable(no_skip)]
pub fn Layout<F, P>(modifier: Modifier, measure_policy: P, content: F) -> NodeId
where
    F: FnMut() + 'static,
    P: MeasurePolicy + Clone + PartialEq + 'static,
{
    compose_layout(
        modifier,
        &measure_policy,
        LayoutEnvironment::current(),
        content,
    )
}

pub(crate) fn compose_layout<F, P>(
    modifier: Modifier,
    measure_policy: &P,
    environment: LayoutEnvironment,
    mut content: F,
) -> NodeId
where
    F: FnMut() + 'static,
    P: MeasurePolicy + Clone + PartialEq,
{
    compose_layout_node(modifier, measure_policy, environment, &mut content)
}

pub(crate) fn compose_layout_dyn<P>(
    modifier: Modifier,
    measure_policy: &P,
    environment: LayoutEnvironment,
    content: &mut dyn FnMut(),
) -> NodeId
where
    P: MeasurePolicy + Clone + PartialEq,
{
    compose_layout_node(modifier, measure_policy, environment, content)
}

// The layout node of `compose_layout` and its children's bracket, compiled
// once: inlined, it puts the modifier's drop and the bracket into the body of
// every widget call, about 200 bytes of wasm a call.
#[inline(never)]
fn compose_layout_node(
    mut modifier: Modifier,
    policy: &dyn PolicyUpdate,
    environment: LayoutEnvironment,
    content: &mut dyn FnMut(),
) -> NodeId {
    if modifier.has_provided_locals() {
        return compose_layout_node_with_locals(modifier, policy, environment, content);
    }
    // One composer lookup for the node and its children's bracket: each
    // lookup reads a thread-local.
    let id = cranpose_core::with_current_composer(|composer| {
        let (id, _) = emit_layout_node(composer, &mut modifier, policy, environment);
        composer.push_parent(id);
        content();
        composer.pop_parent_typed::<LayoutNode>();
        id
    });
    if modifier.is_trivial_to_drop() {
        std::mem::forget(modifier);
    }
    id
}

#[cold]
#[inline(never)]
fn compose_layout_node_with_locals(
    mut modifier: Modifier,
    policy: &dyn PolicyUpdate,
    environment: LayoutEnvironment,
    content: &mut dyn FnMut(),
) -> NodeId {
    let provided = modifier.provided_composition_locals();
    cranpose_core::with_current_composer(|composer| {
        let (id, _) = emit_layout_node(composer, &mut modifier, policy, environment);
        composer.push_parent(id);
        if provided.is_empty() {
            content();
        } else {
            compose_children_under_locals(composer, id, provided, content);
        }
        composer.pop_parent_typed::<LayoutNode>();
        id
    })
}

// A layout node with no children, compiled once for each kind of modifier.
#[inline(never)]
pub(crate) fn compose_empty_layout(
    mut modifier: impl NodeModifier,
    environment: LayoutEnvironment,
) -> NodeId {
    if modifier.has_provided_locals() {
        return compose_empty_layout_with_locals(modifier, environment);
    }
    let id = cranpose_core::with_current_composer(|composer| {
        let (id, held) = emit_layout_node(
            composer,
            &mut modifier,
            &crate::layout::policies::EmptyMeasurePolicy,
            environment,
        );
        // A made node has no children to sync. Inside a subcomposition
        // its empty sync would settle its layout dirt, which its parent's
        // sync of its new child carries up already.
        if held != HeldChildren::Made {
            composer.compose_no_children(id, held == HeldChildren::Some);
        }
        id
    });
    if modifier.is_trivial_to_drop() {
        std::mem::forget(modifier);
    }
    id
}

#[cold]
#[inline(never)]
fn compose_empty_layout_with_locals(
    mut modifier: impl NodeModifier,
    environment: LayoutEnvironment,
) -> NodeId {
    let provided = modifier.provided_locals();
    cranpose_core::with_current_composer(|composer| {
        let (id, held) = emit_layout_node(
            composer,
            &mut modifier,
            &crate::layout::policies::EmptyMeasurePolicy,
            environment,
        );
        if provided.is_empty() {
            if held != HeldChildren::Made {
                composer.compose_no_children(id, held == HeldChildren::Some);
            }
        } else {
            composer.push_parent(id);
            compose_under_locals(provided, &mut || {});
            composer.pop_parent();
        }
        id
    })
}

// The steps of emitting a layout node that know its policy's type;
// `emit_layout_node` takes the rest, compiled once for every policy type.
trait PolicyUpdate {
    // The policy as a node holds it.
    fn held(&self) -> StoredMeasurePolicy;
    // Gives `node` the policy, unless the one it holds equals it.
    fn update(&self, node: &mut LayoutNode);
}

impl<P: MeasurePolicy + Clone + PartialEq> PolicyUpdate for P {
    #[inline]
    fn held(&self) -> StoredMeasurePolicy {
        held_policy(self)
    }

    #[inline]
    fn update(&self, node: &mut LayoutNode) {
        if std::any::TypeId::of::<P>()
            == std::any::TypeId::of::<crate::layout::policies::EmptyMeasurePolicy>()
        {
            if !node
                .layout_runtime_state()
                .borrow()
                .has_empty_measure_policy()
            {
                node.set_stored_measure_policy(StoredMeasurePolicy::empty());
            }
            return;
        }
        let held = {
            let runtime_state = node.layout_runtime_state().borrow();
            let current: &dyn std::any::Any = runtime_state.measure_policy();
            current.downcast_ref::<P>() == Some(self)
        };
        if !held {
            node.set_stored_measure_policy(held_policy(self));
        }
    }
}

// What a layout node's modifier is set from: a modifier, or what makes one
// only when the node does not hold it already.
#[derive(Clone, Copy)]
pub(crate) enum ModifierApply {
    Fill,
    Set,
}

pub(crate) trait NodeModifier {
    // Whether the modifier may provide composition locals.
    fn has_provided_locals(&self) -> bool;
    // Whether dropping this modifier after filling requires no destructor work.
    fn is_trivial_to_drop(&self) -> bool;
    // The composition locals the modifier provides.
    fn provided_locals(&self) -> Vec<cranpose_core::ProvidedValue>;
    // Syncs this modifier onto a newly filled layout node.
    fn fill_modifier(&mut self, node: &mut LayoutNode);
    // Sets the modifier on `node`; a modifier may give its value to the node
    // and stay empty.
    fn set_on(&mut self, node: &mut LayoutNode);
}

impl NodeModifier for Modifier {
    #[inline]
    fn has_provided_locals(&self) -> bool {
        Self::has_provided_locals(self)
    }

    #[inline]
    fn is_trivial_to_drop(&self) -> bool {
        Self::is_trivial_to_drop(self)
    }

    fn provided_locals(&self) -> Vec<cranpose_core::ProvidedValue> {
        self.provided_composition_locals()
    }

    fn fill_modifier(&mut self, node: &mut LayoutNode) {
        if self.is_empty() {
            #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
            node.fill_fresh_empty();
            return;
        }
        if let Some(packed) = self.as_packed()
            && node.fill_fresh_packed(packed)
        {
            return;
        }
        apply_modifier_fill_slow(self, node);
    }

    fn set_on(&mut self, node: &mut LayoutNode) {
        node.set_modifier(std::mem::take(self));
    }
}

// What an emit did with its layout node.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Emitted {
    // The node was there and updated in place, and holds children.
    KeptWithChildren,
    // The node was there and updated in place, and holds no children.
    KeptEmpty,
    // The emit made the node, which holds them already and no children.
    Made,
    // A node made as `Made` is, whose chain reads modifier locals: it takes
    // its modifier again, from the parent it names now.
    MadeReadingLocals,
}

#[cold]
#[inline(never)]
fn apply_modifier_fill_slow(modifier: &Modifier, node: &mut LayoutNode) {
    node.apply_modifier(modifier, None, ModifierApply::Fill);
}

#[cold]
#[inline(never)]
fn fill_pooled_node(
    node: &mut LayoutNode,
    policy: &dyn PolicyUpdate,
    environment: &LayoutEnvironment,
) {
    node.fill_pooled(policy.held(), *environment);
}

// Fills the shell that an emit made into its layout node. Inlined into
// `emit_new_recyclable` (already out of line from reuse) on native targets so
// `RecyclableShell::Fresh` constant-folds the pooled branch away.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn fill_layout_node(
    node: &mut LayoutNode,
    shell: cranpose_core::RecyclableShell,
    modifier: &mut dyn NodeModifier,
    policy: &dyn PolicyUpdate,
    environment: &LayoutEnvironment,
) -> Emitted {
    if shell == cranpose_core::RecyclableShell::Pooled {
        fill_pooled_node(node, policy, environment);
    }
    modifier.fill_modifier(node);
    if node
        .modifier_capabilities()
        .contains(NodeCapabilities::MODIFIER_LOCALS)
    {
        Emitted::MadeReadingLocals
    } else {
        #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
        if node.cache().modifier_dirty() {
            node.sync_fresh_coordinator_chain();
        }
        Emitted::Made
    }
}

// Emits and updates a layout node; returns it and whether it holds children.
// The node keeps the policy it holds while `policy` equals it. One body for
// every policy and modifier, inlined into its two callers, which are out of
// line themselves.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn emit_layout_node(
    composer: &cranpose_core::Composer,
    modifier: &mut dyn NodeModifier,
    policy: &dyn PolicyUpdate,
    environment: LayoutEnvironment,
) -> (NodeId, HeldChildren) {
    let mut args = (&mut *modifier, policy, environment);
    let (id, emitted) = composer.emit_recyclable_node_with(
        &mut args,
        |args| LayoutNode::fresh(args.1.held(), args.2),
        |args, node: &mut LayoutNode, shell| fill_layout_node(node, shell, args.0, args.1, &args.2),
        |args, node: &mut LayoutNode| {
            args.0.set_on(node);
            args.1.update(node);
            node.set_environment(&args.2);
            if node.children_is_empty() {
                Emitted::KeptEmpty
            } else {
                Emitted::KeptWithChildren
            }
        },
    );
    let held = match emitted {
        Emitted::KeptWithChildren => HeldChildren::Some,
        Emitted::KeptEmpty => HeldChildren::None,
        Emitted::Made => HeldChildren::Made,
        Emitted::MadeReadingLocals => {
            finish_made_reading_locals(composer, id, modifier, policy, environment);
            HeldChildren::Made
        }
    };
    (id, held)
}

#[cold]
#[inline(never)]
fn finish_made_reading_locals(
    composer: &cranpose_core::Composer,
    id: NodeId,
    modifier: &mut dyn NodeModifier,
    policy: &dyn PolicyUpdate,
    environment: LayoutEnvironment,
) {
    if let Err(err) = composer.with_node_mut(id, |node: &mut LayoutNode| {
        modifier.set_on(node);
        policy.update(node);
        node.set_environment(&environment);
    }) {
        debug_assert!(false, "failed to update Layout node: {err}");
    }
}

// The children a node holds when its emit returns.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HeldChildren {
    // Children of its last composition.
    Some,
    // None.
    None,
    // None, and none ever: the emit made the node, so its composition
    // closes no list of children it held.
    Made,
}

// Composes the children of the layout node `id`, whose modifier provides
// `provided`. A window root's modifier provides locals, so its children
// compose here, with the window's popup layer after them.
#[cold]
#[inline(never)]
fn compose_children_under_locals(
    composer: &cranpose_core::Composer,
    id: NodeId,
    provided: Vec<cranpose_core::ProvidedValue>,
    content: &mut dyn FnMut(),
) {
    let window_root = composer
        .with_node_mut(id, |node: &mut LayoutNode| node.is_window_root())
        .unwrap_or(false);
    if window_root {
        super::popup::compose_window_content(provided, content);
    } else {
        cranpose_core::CompositionLocalProvider(provided, content);
    }
}

fn compose_under_locals(provided: Vec<cranpose_core::ProvidedValue>, content: &mut dyn FnMut()) {
    if provided.is_empty() {
        content();
        return;
    }
    cranpose_core::CompositionLocalProvider(provided, content);
}

/// Emits a layout node whose `measure_policy` composes its children during measurement, so the
/// children can depend on the incoming constraints. Compose's `SubcomposeLayout`.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
#[inline]
pub fn SubcomposeLayout(
    modifier: Modifier,
    measure_policy: impl for<'scope> Fn(
        &mut SubcomposeMeasureScopeImpl<'scope>,
        Constraints,
    ) -> MeasureResult
    + 'static,
) -> NodeId {
    compose_subcompose_layout(modifier, Rc::new(measure_policy))
}

#[inline(never)]
fn compose_subcompose_layout(
    modifier: Modifier,
    current_policy: Rc<SubcomposeMeasurePolicy>,
) -> NodeId {
    let _source_scope = cranpose_core::__inline_source_scope(
        "SubcomposeLayout",
        file!(),
        line!(),
        env!("CARGO_MANIFEST_DIR"),
    );
    cranpose_core::debug_label_current_scope("SubcomposeLayout");
    let policy_cell =
        cranpose_core::remember(|| Rc::new(RefCell::new(None::<Rc<SubcomposeMeasurePolicy>>)))
            .with(|cell| Rc::clone(cell));
    let policy_captures_changed = policy_cell
        .borrow()
        .as_ref()
        .is_none_or(|previous| !Rc::ptr_eq(previous, &current_policy));
    policy_cell.replace(Some(current_policy));
    let policy = cranpose_core::remember::<Rc<SubcomposeMeasurePolicy>>(move || {
        Rc::new(move |scope, constraints| {
            let current = policy_cell.borrow().clone();
            match current {
                Some(current) => current(scope, constraints),
                None => empty_subcompose_measure_result(constraints),
            }
        })
    })
    .with(|policy| Rc::clone(policy));
    let id = cranpose_core::with_current_composer(|composer| {
        composer.emit_node(|| SubcomposeLayoutNode::new(modifier.clone(), Rc::clone(&policy)))
    });
    let captured_context =
        cranpose_core::with_current_composer(cranpose_core::Composer::capture_composition_context);
    let composed_density = crate::density::density();
    let direction = crate::layout_direction();
    if let Err(err) = cranpose_core::with_node_mut(id, |node: &mut SubcomposeLayoutNode| {
        node.set_modifier(modifier);
        node.set_measure_policy(policy);
        node.set_captured_context(captured_context);
        node.set_density(composed_density);
        node.set_layout_direction(direction);
        if policy_captures_changed {
            node.invalidate_subcomposition();
        }
    }) {
        debug_assert!(false, "failed to update SubcomposeLayout node: {err}");
    }
    id
}

fn empty_subcompose_measure_result(constraints: Constraints) -> MeasureResult {
    let (width, height) = constraints.constrain(0.0, 0.0);
    MeasureResult::new(Size { width, height }, Vec::new())
}

/// Composes `content` with a scope that exposes the incoming constraints. All children are placed
/// at the top start corner. Compose's `BoxWithConstraints`.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
#[inline]
pub fn BoxWithConstraints<F>(modifier: Modifier, content: F) -> NodeId
where
    F: FnMut(BoxWithConstraintsScopeImpl) + 'static,
{
    let content_ref: Rc<RefCell<dyn FnMut(BoxWithConstraintsScopeImpl)>> =
        Rc::new(RefCell::new(content));
    compose_box_with_constraints(modifier, content_ref)
}

#[inline(never)]
fn compose_box_with_constraints(
    modifier: Modifier,
    content_ref: Rc<RefCell<dyn FnMut(BoxWithConstraintsScopeImpl)>>,
) -> NodeId {
    let _source_scope = cranpose_core::__inline_source_scope(
        "BoxWithConstraints",
        file!(),
        line!(),
        env!("CARGO_MANIFEST_DIR"),
    );
    SubcomposeLayout(modifier, move |scope, constraints| {
        let scope_impl = BoxWithConstraintsScopeImpl::new(constraints);
        let scope_for_content = scope_impl;
        let measurables = {
            let content_ref = Rc::clone(&content_ref);
            scope.subcompose(SlotId::new(0), constraints, move || {
                cranpose_core::debug_label_current_scope("BoxWithConstraints.slot(0)");
                let mut content = content_ref.borrow_mut();
                content(scope_for_content);
            })
        };
        let child_constraints = Constraints {
            min_width: 0.0,
            max_width: constraints.max_width,
            min_height: 0.0,
            max_height: constraints.max_height,
        };

        let mut width = 0.0_f32;
        let mut height = 0.0_f32;
        let mut placements = Vec::with_capacity(measurables.len());

        for measurable in measurables {
            let placeable = scope.measure(measurable, child_constraints);
            width = width.max(placeable.width());
            height = height.max(placeable.height());
            placements.push(Placement::new(placeable.node_id(), 0.0, 0.0, 0.0));
        }

        width = width.clamp(constraints.min_width, constraints.max_width);
        height = height.clamp(constraints.min_height, constraints.max_height);
        scope.layout(width, height, placements)
    })
}

#[cfg(test)]
#[path = "tests/layout_tests.rs"]
mod tests;
