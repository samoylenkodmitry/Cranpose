use std::cell::Cell;

pub(super) fn demo_random_u32() -> u32 {
    #[cfg(not(any(
        target_os = "zkvm",
        all(target_os = "hermit", target_vendor = "cranos")
    )))]
    {
        let mut buf = [0u8; 4];
        match getrandom::fill(&mut buf) {
            Ok(()) => u32::from_le_bytes(buf),
            Err(_) => fallback_demo_random_u32(),
        }
    }
    #[cfg(any(
        target_os = "zkvm",
        all(target_os = "hermit", target_vendor = "cranos")
    ))]
    {
        fallback_demo_random_u32()
    }
}

fn fallback_demo_random_u32() -> u32 {
    thread_local! {
        static FALLBACK_RANDOM_STATE: Cell<u32> = const { Cell::new(0x9E37_79B9) };
    }

    FALLBACK_RANDOM_STATE.with(|state| {
        let next = state.get().wrapping_add(0x9E37_79B9);
        state.set(next);
        next ^ next.rotate_left(13) ^ next.rotate_right(9)
    })
}
