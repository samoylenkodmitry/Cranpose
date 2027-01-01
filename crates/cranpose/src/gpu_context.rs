use std::{cell::RefCell, rc::Rc, sync::Arc};

use cranpose_core::{OwnedMutableState, RuntimeHandle, runtime::RuntimeId};

/// The GPU objects a Cranpose renderer draws with, for code that draws into
/// textures Cranpose shows, such as a game engine rendering into an
/// [`ExternalTexture`](crate::prelude::ExternalTexture).
///
/// A page with a device of its own calls `wgpu::enable_wgsl_on_gl()` before it
/// makes a shader of WGSL. [`gpu_context`] does so for the device of Cranpose.
///
/// Work submitted to [`queue`](Self::queue) before Cranpose draws a frame is
/// finished before that frame samples its results, so a texture drawn on this
/// device is shown without a copy.
#[derive(Clone, Debug)]
pub struct GpuContext {
    /// The instance the adapter came from.
    pub instance: wgpu::Instance,
    /// The adapter the device was created on.
    pub adapter: wgpu::Adapter,
    /// The device Cranpose renders with.
    pub device: Arc<wgpu::Device>,
    /// The queue Cranpose submits its frames to.
    pub queue: Arc<wgpu::Queue>,
}

impl GpuContext {
    /// Wraps `content` so [`gpu_context`] returns this context on every composition.
    ///
    /// External GPU hosts that construct `AppShell` directly with `WgpuRenderer`
    /// use this helper to share the device with composables.
    pub fn provide(self, content: impl FnMut() + 'static) -> impl FnMut() + 'static {
        provide_gpu_context(self, content)
    }
}

impl PartialEq for GpuContext {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.device, &other.device) && Arc::ptr_eq(&self.queue, &other.queue)
    }
}

/// What code that renders with Cranpose's device (see [`GpuContext`])
/// needs from it beyond what Cranpose asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuRequirements {
    /// Features enabled where the adapter offers them. Experimental features
    /// stay off.
    pub features: wgpu::Features,
    /// Whether the device takes the adapter's limits instead of wgpu's
    /// defaults.
    pub adapter_limits: bool,
}

impl GpuRequirements {
    /// The features of `adapter` these requirements enable.
    pub fn features_on(&self, adapter: &wgpu::Adapter) -> wgpu::Features {
        self.features & (adapter.features() - wgpu::Features::all_experimental_mask())
    }

    /// The limits a device on `adapter` is created with, where `own` are the
    /// limits the platform asks for by itself.
    pub fn limits_on(&self, adapter: &wgpu::Adapter, own: wgpu::Limits) -> wgpu::Limits {
        if self.adapter_limits {
            adapter.limits()
        } else {
            own
        }
    }
}

#[derive(Clone)]
pub(crate) struct GpuContextSlot {
    inner: Rc<GpuContextCell>,
}

pub(crate) struct GpuContextCell {
    current: RefCell<Option<GpuContext>>,
    // Waits for the device that opens, for a composition that reads the
    // context before the host has set it.
    opened: Option<Box<dyn Fn() -> Option<GpuContext>>>,
    state: RefCell<Option<OwnedMutableState<Option<GpuContext>>>>,
    replaceable: bool,
}

impl GpuContextSlot {
    pub(crate) fn fixed(gpu: GpuContext) -> Self {
        Self {
            inner: Rc::new(GpuContextCell {
                current: RefCell::new(Some(gpu)),
                opened: None,
                state: RefCell::new(None),
                replaceable: false,
            }),
        }
    }
}

#[cfg(any(
    feature = "desktop-shell",
    all(feature = "android", target_os = "android"),
    all(feature = "ios", target_os = "ios"),
    cranpose_web_runtime,
    test
))]
#[expect(
    clippy::multiple_inherent_impl,
    reason = "replacement methods only compile on hosts that recover lost devices"
)]
impl GpuContextSlot {
    #[cfg(any(
        feature = "desktop-shell",
        all(feature = "ios", target_os = "ios"),
        cranpose_web_runtime,
        test
    ))]
    pub(crate) fn replaceable(gpu: Option<GpuContext>) -> Self {
        Self::with(gpu, None)
    }

    #[cfg(any(all(feature = "android", target_os = "android"), test))]
    pub(crate) fn opening(opened: impl Fn() -> Option<GpuContext> + 'static) -> Self {
        Self::with(None, Some(Box::new(opened)))
    }

    fn with(gpu: Option<GpuContext>, opened: Option<Box<dyn Fn() -> Option<GpuContext>>>) -> Self {
        Self {
            inner: Rc::new(GpuContextCell {
                current: RefCell::new(gpu),
                opened,
                state: RefCell::new(None),
                replaceable: true,
            }),
        }
    }

    // Whether `gpu` replaces another device, whose resources are gone.
    pub(crate) fn set(&self, gpu: GpuContext) -> bool {
        let replaced = {
            let mut current = self.inner.current.borrow_mut();
            if current.as_ref() == Some(&gpu) {
                return false;
            }
            current.replace(gpu.clone()).is_some()
        };
        let handle = self
            .inner
            .state
            .borrow()
            .as_ref()
            .map(OwnedMutableState::handle);
        if let Some(handle) = handle {
            handle.set(Some(gpu));
        }
        replaced
    }
}

impl GpuContextCell {
    fn read(&self, runtime: RuntimeHandle) -> Option<GpuContext> {
        if let Some(handle) = self.state.borrow().as_ref().map(OwnedMutableState::handle) {
            return handle.get();
        }
        if self.current.borrow().is_none() {
            let opened = self.opened.as_ref().and_then(|opened| opened());
            self.current.replace(opened);
        }
        let initial = self.current.borrow().clone();
        if self.replaceable {
            let owned = OwnedMutableState::with_runtime(initial, runtime);
            let handle = owned.handle();
            *self.state.borrow_mut() = Some(owned);
            return handle.get();
        }
        initial
    }
}

struct SlotRegistration {
    id: RuntimeId,
}

impl Drop for SlotRegistration {
    fn drop(&mut self) {
        crate::thread_state::with(|state| {
            let mut slots = state.gpu_contexts.borrow_mut();
            if let Some(index) = slots.iter().position(|(id, _)| *id == self.id) {
                slots.swap_remove(index);
            }
        });
    }
}

/// The GPU context of the window this composition draws into. `None` on
/// platforms that do not share their device yet. On desktop a lost device is
/// replaced and this returns the new one, so code that made GPU resources
/// on the old device keys them on the context and makes them again.
///
/// In a page this call also lets the device take shaders written as WGSL, by
/// `wgpu::enable_wgsl_on_gl()`.
pub fn gpu_context() -> Option<GpuContext> {
    #[cfg(target_arch = "wasm32")]
    wgpu::enable_wgsl_on_gl();
    framework_gpu_context()
}

// `gpu_context` for the framework's own passes, whose shaders come with their
// GLSL: a page that uses only these links no WGSL compiler.
pub(crate) fn framework_gpu_context() -> Option<GpuContext> {
    let runtime = cranpose_core::composer_context::try_with_composer(
        cranpose_core::Composer::runtime_handle,
    )?;
    let id = runtime.id();
    let cell = crate::thread_state::with(|state| {
        state
            .gpu_contexts
            .borrow()
            .iter()
            .find(|(entry_id, _)| *entry_id == id)
            .map(|(_, cell)| Rc::clone(cell))
    })?;
    cell.read(runtime)
}

pub(crate) fn provide_gpu_context(
    context: GpuContext,
    content: impl FnMut() + 'static,
) -> impl FnMut() + 'static {
    provide_gpu_context_slot(GpuContextSlot::fixed(context), content)
}

// Gives `content` the GPU context stored in `slot` once per composition
// runtime, so root recompositions do not clone the context or allocate a
// provider entry; only `GpuContextSlot::set` publishes a replacement.
pub(crate) fn provide_gpu_context_slot(
    slot: GpuContextSlot,
    mut content: impl FnMut() + 'static,
) -> impl FnMut() + 'static {
    let mut registration = None;
    move || {
        if registration.is_none()
            && let Some(id) = cranpose_core::composer_context::try_with_composer(|composer| {
                composer.runtime_handle().id()
            })
        {
            crate::thread_state::with(|state| {
                let mut slots = state.gpu_contexts.borrow_mut();
                if let Some((_, existing)) = slots.iter_mut().find(|(entry_id, _)| *entry_id == id)
                {
                    *existing = Rc::clone(&slot.inner);
                } else {
                    slots.push((id, Rc::clone(&slot.inner)));
                }
            });
            registration = Some(SlotRegistration { id });
        }
        content();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "tests/gpu_context_tests.rs"]
mod tests;
