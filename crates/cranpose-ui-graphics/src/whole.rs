//! `f32::floor`, `f32::ceil` and `f32::round` without a library call.
//!
//! A target with no instruction that rounds a float, as the ESP32-S3, ARMv7
//! and baseline x86 are, calls `floorf`, `ceilf` and `roundf` for them, and
//! layout, the placing of draws and the software renderer round several
//! coordinates of each item. There these functions truncate through the
//! integer conversion such targets do have and step by the exact remainder.
//! Every result is the one the `f32` method gives, bit for bit, signed
//! zeros, infinities and NaN included. Targets that round in one instruction
//! use the method.

/// Whether the target rounds a float up, down and toward zero in one
/// instruction.
const ROUNDS_IN_HARDWARE: bool = !cfg!(any(
    target_arch = "xtensa",
    target_arch = "arm",
    all(
        any(target_arch = "x86", target_arch = "x86_64"),
        not(target_feature = "sse4.1")
    )
));

/// Whether the target rounds a half away from zero without a library call.
/// WebAssembly has an instruction for the even neighbour of a half alone.
const ROUNDS_HALVES_IN_HARDWARE: bool = ROUNDS_IN_HARDWARE && !cfg!(target_family = "wasm");

/// From this magnitude up every `f32` is whole.
pub const WHOLE_FROM: f32 = 8_388_608.0;

/// From this magnitude up every `f64` is whole.
pub const WHOLE_FROM_F64: f64 = 4_503_599_627_370_496.0;

// The float below a half: a half itself would lift 0.49999997 to one.
const HALF_DOWN: f32 = 0.5_f32.next_down();

/// `value` without its fraction, and the fraction, for a magnitude below
/// 2^23, where both are exact; `None` for a value that is whole already,
/// infinite or NaN.
#[inline(always)]
fn split(value: f32) -> Option<(f32, f32)> {
    // A NaN fails the comparison too.
    (value.abs() < WHOLE_FROM).then(|| {
        let whole = (value as i32) as f32;
        (whole, value - whole)
    })
}

/// `value.floor()`.
#[inline(always)]
pub fn floor(value: f32) -> f32 {
    if ROUNDS_IN_HARDWARE {
        return value.floor();
    }
    if value.to_bits() < WHOLE_FROM.to_bits() {
        let near = (value + WHOLE_FROM) - WHOLE_FROM;
        let over = if near > value { 1.0 } else { 0.0 };
        return near - over;
    }
    floor_slow(value)
}

#[cold]
#[inline(never)]
fn floor_slow(value: f32) -> f32 {
    match split(value) {
        Some((whole, fraction)) if fraction < 0.0 => whole - 1.0,
        Some((whole, _)) => whole.copysign(value),
        None => value,
    }
}

/// `value.ceil()`.
#[inline(always)]
pub fn ceil(value: f32) -> f32 {
    if ROUNDS_IN_HARDWARE {
        return value.ceil();
    }
    if value.to_bits() < WHOLE_FROM.to_bits() {
        let near = (value + WHOLE_FROM) - WHOLE_FROM;
        let under = if near < value { 1.0 } else { 0.0 };
        return near + under;
    }
    ceil_slow(value)
}

#[cold]
#[inline(never)]
fn ceil_slow(value: f32) -> f32 {
    match split(value) {
        Some((whole, fraction)) if fraction > 0.0 => whole + 1.0,
        Some((whole, _)) => whole.copysign(value),
        None => value,
    }
}

/// `value.round()`: halves away from zero.
#[inline(always)]
pub fn round(value: f32) -> f32 {
    if ROUNDS_HALVES_IN_HARDWARE {
        return value.round();
    }
    if ROUNDS_IN_HARDWARE {
        return (value + HALF_DOWN.copysign(value)).trunc();
    }
    if value.to_bits() < WHOLE_FROM.to_bits() {
        let up = value + HALF_DOWN;
        let near = (up + WHOLE_FROM) - WHOLE_FROM;
        let over = if near > up { 1.0 } else { 0.0 };
        return near - over;
    }
    round_slow(value)
}

#[cold]
#[inline(never)]
fn round_slow(value: f32) -> f32 {
    let size = value.abs();
    if size < WHOLE_FROM {
        (to_i32(size + HALF_DOWN) as f32).copysign(value)
    } else {
        value
    }
}

/// `value.round()` (halves away from zero) for a finite `value` with
/// `value.abs() < WHOLE_FROM`.
///
/// Uses pure float arithmetic on targets without hardware rounding so callers
/// rounding several edges together auto-vectorize without integer-domain
/// saturation guards.
#[inline]
pub fn round_bounded(value: f32) -> f32 {
    debug_assert!(
        value.abs() < WHOLE_FROM,
        "bounded value must have magnitude below WHOLE_FROM"
    );
    if ROUNDS_HALVES_IN_HARDWARE {
        return value.round();
    }
    if ROUNDS_IN_HARDWARE {
        return (value + HALF_DOWN.copysign(value)).trunc();
    }
    let size = value.abs();
    let up = size + HALF_DOWN;
    let near = (up + WHOLE_FROM) - WHOLE_FROM;
    let over = if near > up { 1.0 } else { 0.0 };
    (near - over).copysign(value)
}

/// `to_i32(round(value))`: halves away from zero, saturating at the ends of
/// `i32` and returning `0` for NaN.
#[expect(
    clippy::inline_always,
    reason = "each drawn glyph asks for it, and an opt-level of z leaves a call"
)]
#[inline(always)]
pub fn round_to_i32(value: f32) -> i32 {
    if let Some(whole) = try_round_to_i32_fast(value) {
        return whole;
    }
    round_to_i32_slow(value)
}

/// Fast-path [`round_to_i32`] without calling the cold fallback: returns
/// `Some` for every input on targets with hardware rounding and for
/// non-negative values below `2^22` elsewhere, and `None` otherwise so hot
/// loops can bail out without spilling registers for a cold call.
#[inline]
pub fn try_round_to_i32_fast(value: f32) -> Option<i32> {
    if ROUNDS_HALVES_IN_HARDWARE {
        return Some(to_i32(value.round()));
    }
    if ROUNDS_IN_HARDWARE {
        return Some(to_i32(value + HALF_DOWN.copysign(value)));
    }
    // Non-negative values below 2^22 fit in the 2^23 mantissa grid without
    // saturating float-to-int conversions; one unsigned bit test rejects
    // negative, infinite, NaN and large inputs. `magic = value + WHOLE_FROM`
    // rounds to nearest even; `magic - (WHOLE_FROM - 0.5)` equals `near + 0.5`
    // exactly by Sterbenz's lemma, so `value >= half_up` is true solely for
    // even halves `2k + 0.5`, lifting them away from zero.
    const MAX_FAST_BITS: u32 = 4_194_304.0_f32.to_bits();
    const WHOLE_FROM_LESS_HALF: f32 = WHOLE_FROM - 0.5;
    if value.to_bits() < MAX_FAST_BITS {
        let magic = value + WHOLE_FROM;
        let half_up = magic - WHOLE_FROM_LESS_HALF;
        let whole = (magic.to_bits() - WHOLE_FROM.to_bits()) as i32;
        return Some(whole + i32::from(value >= half_up));
    }
    None
}

#[cold]
#[inline(never)]
fn round_to_i32_slow(value: f32) -> i32 {
    to_i32(round(value))
}

/// Whether `value` has no fraction; an infinite one and NaN do not count as
/// whole.
#[inline(always)]
pub fn is_whole(value: f32) -> bool {
    if ROUNDS_IN_HARDWARE {
        return value.fract() == 0.0;
    }
    if value.to_bits() < WHOLE_FROM.to_bits() {
        return ((value + WHOLE_FROM) - WHOLE_FROM).to_bits() == value.to_bits();
    }
    is_whole_slow(value)
}

#[cold]
#[inline(never)]
fn is_whole_slow(value: f32) -> bool {
    match split(value) {
        Some((_, fraction)) => fraction == 0.0,
        None => value.abs() < f32::INFINITY,
    }
}

/// `size.floor()`, for a `size` from 0 to [`WHOLE_FROM_F64`].
#[inline(always)]
pub fn floor_size(size: f64) -> f64 {
    if ROUNDS_IN_HARDWARE {
        return size.floor();
    }
    // The sum holds no fraction, so it is the whole number nearest `size`.
    let near = (size + WHOLE_FROM_F64) - WHOLE_FROM_F64;
    let over = if near > size { 1.0 } else { 0.0 };
    near - over
}

/// `value.floor() as u32` for a finite `value` in `0.0..=WHOLE_FROM`.
#[inline]
pub fn floor_u32_bounded(value: f32) -> u32 {
    debug_assert!(
        (0.0..=WHOLE_FROM).contains(&value),
        "bounded pixel coordinate must lie in 0.0..=WHOLE_FROM"
    );
    #[cfg(any(target_family = "wasm", target_arch = "aarch64"))]
    {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "caller guarantees 0.0 <= value <= WHOLE_FROM; lint fires under clippy_budget"
        )]
        let whole = value as u32;
        whole
    }
    #[cfg(not(any(target_family = "wasm", target_arch = "aarch64")))]
    {
        let magic = value + WHOLE_FROM;
        let near = magic - WHOLE_FROM;
        (magic.to_bits() - WHOLE_FROM.to_bits()) - u32::from(near > value)
    }
}

/// `value` as a whole number, its fraction dropped toward zero: what a
/// pixel position or count rounded with [`floor`], [`ceil`] or [`round`]
/// holds. Saturates at the ends of `i32`; 0 for NaN.
#[inline(always)]
pub fn to_i32(value: f32) -> i32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the conversion saturates, which is what a pixel position wants"
    )]
    let whole = value as i32;
    whole
}
