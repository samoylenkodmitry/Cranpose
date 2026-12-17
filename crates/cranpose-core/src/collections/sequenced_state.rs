use std::{cell::Cell, hash::BuildHasher};

use foldhash::{
    SharedSeed,
    fast::{FoldHasher, SeedableRandomState},
};

/// The step between two seeds of a thread: 2^64 over the golden ratio, odd,
/// so a thread's seeds stay distinct for 2^64 maps.
const SEED_STEP: u64 = 0x9e37_79b9_7f4a_7c15;

thread_local! {
    static LAST_SEED: Cell<u64> = const { Cell::new(0) };
}

/// What the framework's maps hash with under the `fixed-hash-seed` feature:
/// foldhash, seeded by the next step of a sequence that each thread starts
/// anew. Each map still gets its own seed, so moving one map's entries into
/// another stays fast. A run that creates its maps in the same order on each
/// thread hashes alike on every launch, so its instruction counts repeat.
/// It is not suited to hashing untrusted input.
#[derive(Clone, Debug)]
pub struct SequencedState(SeedableRandomState);

impl Default for SequencedState {
    fn default() -> Self {
        let seed = LAST_SEED.with(|last| {
            let seed = last.get().wrapping_add(SEED_STEP);
            last.set(seed);
            seed
        });
        Self(SeedableRandomState::with_seed(
            seed,
            SharedSeed::global_fixed(),
        ))
    }
}

impl BuildHasher for SequencedState {
    type Hasher = FoldHasher<'static>;

    #[inline]
    fn build_hasher(&self) -> FoldHasher<'static> {
        self.0.build_hasher()
    }
}
