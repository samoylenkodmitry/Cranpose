//! Optional composition origins for development tools.

/// A composable definition active when a layout node was emitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceLocation {
    /// Composable function name.
    pub name: &'static str,
    /// Source file reported by the compiler.
    pub file: &'static str,
    /// One-based declaration line.
    pub line: u32,
    /// Package directory reported by the compiler.
    pub manifest_dir: &'static str,
    #[cfg(all(feature = "inspection", debug_assertions))]
    recompositions: Option<RecompositionCounter>,
}

impl SourceLocation {
    /// Body executions after the initial composition for this composable instance.
    /// Returns `None` unless a debug preview enabled recomposition tracking.
    /// A `#[composable(no_skip)]` function runs in its caller's scope, as
    /// Compose's inline composables do, so it has no count either.
    pub fn recompositions(&self) -> Option<u64> {
        #[cfg(all(feature = "inspection", debug_assertions))]
        return self
            .recompositions
            .as_ref()
            .map(|counter| counter.0.executions.get().saturating_sub(1));
        #[cfg(not(all(feature = "inspection", debug_assertions)))]
        None
    }
}

#[cfg(all(feature = "inspection", debug_assertions))]
#[derive(Clone, Debug)]
pub(crate) struct RecompositionCounter(std::rc::Rc<Counter>);

#[cfg(all(feature = "inspection", debug_assertions))]
#[derive(Debug)]
struct Counter {
    executions: std::cell::Cell<u64>,
    instance_id: u64,
    name: &'static str,
    file: &'static str,
    line: u32,
    manifest_dir: &'static str,
}

/// A live composable instance, including functions which emit no layout nodes.
#[derive(Debug, PartialEq, Eq)]
pub struct RecompositionInfo {
    /// Identity of this instance for the lifetime of the preview composition thread.
    pub instance_id: u64,
    /// Composable function name.
    pub name: &'static str,
    /// Compiler-reported source file.
    pub file: &'static str,
    /// One-based declaration line.
    pub line: u32,
    /// Compiler-reported package directory.
    pub manifest_dir: &'static str,
    /// Body executions after the initial composition.
    pub recompositions: u64,
}

/// Captures live instances without inspecting or traversing the layout tree.
/// Returns an empty list unless tracking is enabled in a debug inspection build.
pub fn recomposition_snapshot() -> Vec<RecompositionInfo> {
    #[cfg(all(feature = "inspection", debug_assertions))]
    {
        if !crate::thread_state::cells(|cells| cells.track_recompositions.get()) {
            return Vec::new();
        }
        crate::thread_state::runtimes(|state| {
            let mut registry = state.recomposition_counters.borrow_mut();
            let mut result = Vec::with_capacity(registry.len());
            registry.retain(|weak| {
                let Some(scope) = crate::RecomposeScope::upgrade(weak) else {
                    return false;
                };
                if scope.is_effectively_active()
                    && let Some(counter) = scope.inner.recompositions.get()
                {
                    result.push(RecompositionInfo {
                        instance_id: counter.0.instance_id,
                        name: counter.0.name,
                        file: counter.0.file,
                        line: counter.0.line,
                        manifest_dir: counter.0.manifest_dir,
                        recompositions: counter.0.executions.get().saturating_sub(1),
                    });
                }
                true
            });
            result
        })
    }
    #[cfg(not(all(feature = "inspection", debug_assertions)))]
    Vec::new()
}

#[cfg(all(feature = "inspection", debug_assertions))]
impl PartialEq for RecompositionCounter {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(all(feature = "inspection", debug_assertions))]
impl Eq for RecompositionCounter {}

/// Enables counters for composable instances on this preview's composition thread.
/// Tracking defaults to disabled and is compiled out of release builds and builds
/// without `inspection`. Skipped bodies and source call-site markers are not counted.
pub fn set_recomposition_tracking(enabled: bool) {
    #[cfg(all(feature = "inspection", debug_assertions))]
    crate::thread_state::cells(|cells| cells.track_recompositions.set(enabled));
    #[cfg(not(all(feature = "inspection", debug_assertions)))]
    let _ = enabled;
}

#[cfg(all(feature = "inspection", debug_assertions))]
fn record_composition(
    name: &'static str,
    file: &'static str,
    line: u32,
    manifest_dir: &'static str,
) -> Option<RecompositionCounter> {
    if !crate::thread_state::cells(|cells| cells.track_recompositions.get())
        || name.starts_with("__cranpose_call:")
    {
        return None;
    }
    crate::with_current_composer_opt(|composer| {
        // A body counts its runs on its scope, which it makes when its group
        // has none yet.
        let scope = composer.current_recompose_scope()?;
        let counter = scope.inner.recompositions.get_or_init(|| {
            crate::thread_state::runtimes(|state| {
                state
                    .recomposition_counters
                    .borrow_mut()
                    .push(scope.downgrade());
            });
            let instance_id = crate::thread_state::cells(|cells| {
                let next = &cells.next_recomposition_instance;
                let id = next.get().saturating_add(1);
                next.set(id);
                id
            });
            RecompositionCounter(std::rc::Rc::new(Counter {
                executions: std::cell::Cell::new(0),
                instance_id,
                name,
                file,
                line,
                manifest_dir,
            }))
        });
        counter
            .0
            .executions
            .set(counter.0.executions.get().saturating_add(1));
        Some(counter.clone())
    })
    .flatten()
}

/// Restores the composition origin stack when the function returns or unwinds.
#[doc(hidden)]
pub struct SourceScope {
    #[cfg(feature = "inspection")]
    depth: usize,
    marker: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl Drop for SourceScope {
    fn drop(&mut self) {
        #[cfg(feature = "inspection")]
        crate::thread_state::runtimes(|state| state.source_stack.borrow_mut().truncate(self.depth));
    }
}

/// Used by the composable macro for a composable with a scope of its own;
/// compiles to an empty guard without inspection.
#[doc(hidden)]
#[inline]
pub fn __source_scope(
    name: &'static str,
    file: &'static str,
    line: u32,
    manifest_dir: &'static str,
) -> SourceScope {
    enter_source(name, file, line, manifest_dir, Composes::InOwnScope)
}

/// Used by the composable macro for a composable that composes in its
/// caller's scope; compiles to an empty guard without inspection.
#[doc(hidden)]
#[inline]
pub fn __inline_source_scope(
    name: &'static str,
    file: &'static str,
    line: u32,
    manifest_dir: &'static str,
) -> SourceScope {
    enter_source(name, file, line, manifest_dir, Composes::InCallerScope)
}

// A body in its caller's scope runs with the caller's, as Compose's inline
// composables do, so it counts nothing.
#[derive(Clone, Copy)]
enum Composes {
    InOwnScope,
    InCallerScope,
}

#[inline]
fn enter_source(
    name: &'static str,
    file: &'static str,
    line: u32,
    manifest_dir: &'static str,
    #[cfg_attr(
        not(all(feature = "inspection", debug_assertions)),
        expect(unused_variables, reason = "only debug inspection builds count bodies")
    )]
    composes: Composes,
) -> SourceScope {
    // The count comes first: a scope it makes reads the stack for its trace.
    #[cfg(all(feature = "inspection", debug_assertions))]
    let recompositions = match composes {
        Composes::InOwnScope => record_composition(name, file, line, manifest_dir),
        Composes::InCallerScope => None,
    };
    #[cfg(feature = "inspection")]
    let depth = crate::thread_state::runtimes(|state| {
        let mut stack = state.source_stack.borrow_mut();
        let depth = stack.len();
        stack.push(SourceLocation {
            name,
            file,
            line,
            manifest_dir,
            #[cfg(debug_assertions)]
            recompositions,
        });
        depth
    });
    #[cfg(not(feature = "inspection"))]
    let _ = (name, file, line, manifest_dir);
    SourceScope {
        #[cfg(feature = "inspection")]
        depth,
        marker: std::marker::PhantomData,
    }
}

/// Captures the active composable definitions, outermost first.
#[cfg(feature = "inspection")]
pub fn current_source_trace() -> std::rc::Rc<[SourceLocation]> {
    crate::thread_state::runtimes(|state| {
        let stack = state.source_stack.borrow();
        let base = state.source_stack_base.get().min(stack.len());
        std::rc::Rc::from(&stack[base..])
    })
}

#[cfg(feature = "inspection")]
pub(crate) struct SourceContext {
    prev_base: usize,
    prev_len: usize,
}

#[cfg(feature = "inspection")]
impl Drop for SourceContext {
    fn drop(&mut self) {
        crate::thread_state::runtimes(|state| {
            state.source_stack.borrow_mut().truncate(self.prev_len);
            state.source_stack_base.set(self.prev_base);
        });
    }
}

#[cfg(feature = "inspection")]
pub(crate) fn restore_source_trace(trace: &[SourceLocation]) -> SourceContext {
    crate::thread_state::runtimes(|state| {
        let mut stack = state.source_stack.borrow_mut();
        let prev_len = stack.len();
        let prev_base = state.source_stack_base.replace(prev_len);
        stack.extend_from_slice(trace);
        SourceContext {
            prev_base,
            prev_len,
        }
    })
}

#[cfg(all(test, feature = "inspection"))]
#[path = "tests/source_trace_tests.rs"]
mod tests;
