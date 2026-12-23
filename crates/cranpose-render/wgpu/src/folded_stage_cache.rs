use std::sync::{
    Arc, Condvar, Mutex, PoisonError, Weak,
    atomic::{AtomicBool, Ordering},
};

use cranpose_ui_graphics::FxHashMap;
use smallvec::SmallVec;

enum FoldedSlotState {
    Building,
    Ready(wgpu::ShaderModule),
    Failed,
}

struct FoldedStageSlot {
    state: Mutex<FoldedSlotState>,
    ready: Condvar,
}

impl FoldedStageSlot {
    fn is_building(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        matches!(*state, FoldedSlotState::Building)
    }
}

struct FoldedSlotReset<'a> {
    slot: &'a FoldedStageSlot,
    armed: bool,
}

impl Drop for FoldedSlotReset<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self
                .slot
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if matches!(*state, FoldedSlotState::Building) {
                *state = FoldedSlotState::Failed;
            }
            drop(state);
            self.slot.ready.notify_all();
        }
    }
}

// What names a folded stage among those of its shader. The entry point's own
// name tells two names of one hash apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct StageKey {
    pub(crate) stage: u8,
    pub(crate) entry_hash: u64,
    pub(crate) overrides_hash: u64,
    // The descriptor slots its bindings are written for, or 0 where they
    // follow from the shader's source.
    pub(crate) bindings: u64,
}

impl StageKey {
    pub(crate) fn new(
        stage: naga::ShaderStage,
        entry: &str,
        overrides_hash: u64,
        bindings: u64,
    ) -> Self {
        Self {
            stage: stage_key_tag(stage),
            entry_hash: fnv1a_bytes(entry.as_bytes()),
            overrides_hash,
            bindings,
        }
    }
}

type FoldedStageBucket = SmallVec<[(Box<str>, Arc<FoldedStageSlot>); 1]>;
type FoldedStages = FxHashMap<StageKey, FoldedStageBucket>;

#[derive(Default)]
pub(crate) struct FoldedStageCache {
    entries: Mutex<FoldedStages>,
}

static FOLDED_STAGE_CACHES: Mutex<Vec<Weak<FoldedStageCache>>> = Mutex::new(Vec::new());
static HAS_FOLDED_STAGES: AtomicBool = AtomicBool::new(false);

fn stage_key_tag(stage: naga::ShaderStage) -> u8 {
    match stage {
        naga::ShaderStage::Vertex => 0,
        naga::ShaderStage::Fragment => 1,
        naga::ShaderStage::Compute => 2,
        naga::ShaderStage::Task => 3,
        naga::ShaderStage::Mesh => 4,
        naga::ShaderStage::RayGeneration => 5,
        naga::ShaderStage::Miss => 6,
        naga::ShaderStage::AnyHit => 7,
        naga::ShaderStage::ClosestHit => 8,
    }
}

pub(crate) const fn fnv1a_bytes(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut rest = bytes;
    while let [byte, tail @ ..] = rest {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        rest = tail;
    }
    hash
}

fn register_folded_stage_cache(cache: &Arc<FoldedStageCache>) {
    let weak = Arc::downgrade(cache);
    let mut caches = FOLDED_STAGE_CACHES
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    caches.retain(|entry| entry.strong_count() > 0);
    if !caches.iter().any(|entry| Weak::ptr_eq(entry, &weak)) {
        caches.push(weak);
    }
}

pub(crate) fn has_folded_stage_caches() -> bool {
    HAS_FOLDED_STAGES.load(Ordering::Acquire)
}

pub(crate) fn clear_folded_stage_caches() {
    HAS_FOLDED_STAGES.store(false, Ordering::SeqCst);
    let mut folded = FOLDED_STAGE_CACHES
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    folded.retain(|entry| {
        let Some(cache) = entry.upgrade() else {
            return false;
        };
        drop(cache.take_finished());
        true
    });
}

impl FoldedStageCache {
    // Takes out the stages that no thread builds now. One in the build stays,
    // so that a pipeline which needs it next waits for it instead of building
    // it again. With none in the build it allocates nothing.
    fn take_finished(&self) -> FoldedStages {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let mut finished = std::mem::take(&mut *entries);
        finished.retain(|key, bucket| {
            bucket.retain(|(name, slot)| {
                let building = slot.is_building();
                if building {
                    let kept = (std::mem::take(name), Arc::clone(slot));
                    entries.entry(*key).or_default().push(kept);
                }
                !building
            });
            !bucket.is_empty()
        });
        drop(entries);
        finished
    }

    pub(crate) fn get_or_build(
        self: &Arc<Self>,
        key: StageKey,
        entry: &str,
        build: impl FnOnce() -> Option<wgpu::ShaderModule>,
    ) -> Option<wgpu::ShaderModule> {
        let (slot, creator) = {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            let bucket = entries.entry(key).or_default();
            let result = if let Some((_, existing)) =
                bucket.iter().find(|(name, _)| name.as_ref() == entry)
            {
                (Arc::clone(existing), false)
            } else {
                let slot = Arc::new(FoldedStageSlot {
                    state: Mutex::new(FoldedSlotState::Building),
                    ready: Condvar::new(),
                });
                bucket.push((entry.into(), Arc::clone(&slot)));
                (slot, true)
            };
            drop(entries);
            result
        };
        if !creator {
            let mut state = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                match &*state {
                    FoldedSlotState::Ready(module) => return Some(module.clone()),
                    FoldedSlotState::Failed => return None,
                    FoldedSlotState::Building => {
                        state = slot
                            .ready
                            .wait(state)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                }
            }
        }
        let mut reset = FoldedSlotReset {
            slot: &slot,
            armed: true,
        };
        #[cfg(feature = "test-support")]
        if crate::thread_state::with(|state| state.off_frame_builds.get()) {
            crate::pipeline_compiler::CompileHoldPoint::Fold.wait();
        }
        let built = build();
        let next = match &built {
            Some(module) => FoldedSlotState::Ready(module.clone()),
            None => FoldedSlotState::Failed,
        };
        let mut state = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
        *state = next;
        reset.armed = false;
        drop(state);
        slot.ready.notify_all();
        if built.is_some() {
            register_folded_stage_cache(self);
            HAS_FOLDED_STAGES.store(true, Ordering::SeqCst);
        }
        built
    }
}
