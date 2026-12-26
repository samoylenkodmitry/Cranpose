//! `f32::floor`, `f32::ceil` and `f32::round` without a library call.
//!
//! A target with no instruction that rounds a float, as the ESP32-S3, ARMv7
//! and baseline x86 are, calls `floorf`, `ceilf` and `roundf` for them, and
//! layout, the placing of draws and the software renderer round dozens of
//! coordinates for each item. There these functions add 2^23, past which an
//! `f32` holds no fraction, take it away again and step by the exact
//! remainder. Every result is the one the `f32` method gives, bit for bit,
//! signed zeros, infinities and NaN included. Targets that round in one
//! instruction use the method.

/// Whether the target rounds a float up or down in one instruction.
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

/// `size` with `sign`, the sign bit of a float, for a `size` that is zero or
/// has that sign already.
#[inline(always)]
fn signed(size: f32, sign: u32) -> f32 {
    f32::from_bits(size.to_bits() | sign)
}

/// The sign bit of `value`.
#[inline(always)]
fn sign_of(value: f32) -> u32 {
    value.to_bits() & 0x8000_0000
}

/// The whole number nearest `value`, the even one of two as near, for a
/// magnitude below [`WHOLE_FROM`]. A zero may lose its sign.
#[inline(always)]
fn nearest(value: f32, sign: u32) -> f32 {
    let past = signed(WHOLE_FROM, sign);
    (value + past) - past
}

/// `value.floor()`.
#[inline(always)]
pub fn floor(value: f32) -> f32 {
    if ROUNDS_IN_HARDWARE {
        return value.floor();
    }
    // A NaN fails the comparison too.
    if value.abs() < WHOLE_FROM {
        let sign = sign_of(value);
        let near = nearest(value, sign);
        let over = if near > value { 1.0 } else { 0.0 };
        signed(near - over, sign)
    } else {
        value
    }
}

/// `value.ceil()`.
#[inline(always)]
pub fn ceil(value: f32) -> f32 {
    if ROUNDS_IN_HARDWARE {
        return value.ceil();
    }
    if value.abs() < WHOLE_FROM {
        let sign = sign_of(value);
        let near = nearest(value, sign);
        let over = if near < value { -1.0 } else { 0.0 };
        signed(near - over, sign)
    } else {
        value
    }
}

/// `value.round()`: halves away from zero.
#[inline(always)]
pub fn round(value: f32) -> f32 {
    // The float below a half: a half itself would lift 0.49999997 to one.
    const HALF: f32 = 0.5_f32.next_down();
    if ROUNDS_HALVES_IN_HARDWARE {
        return value.round();
    }
    if ROUNDS_IN_HARDWARE {
        return (value + HALF.copysign(value)).trunc();
    }
    let size = value.abs();
    if size < WHOLE_FROM {
        let sum = size + HALF;
        let near = nearest(sum, 0);
        let over = if near > sum { 1.0 } else { 0.0 };
        signed(near - over, sign_of(value))
    } else {
        value
    }
}

/// Whether `value` has no fraction; an infinite one and NaN do not count as
/// whole.
#[inline(always)]
pub fn is_whole(value: f32) -> bool {
    if ROUNDS_IN_HARDWARE {
        return value.fract() == 0.0;
    }
    let size = value.abs();
    if size < WHOLE_FROM {
        nearest(size, 0) - size == 0.0
    } else {
        size < f32::INFINITY
    }
}

/// `size.floor()`, for a `size` from 0 to [`WHOLE_FROM_F64`].
#[inline(always)]
pub fn floor_size(size: f64) -> f64 {
    if ROUNDS_IN_HARDWARE {
        return size.floor();
    }
    let near = (size + WHOLE_FROM_F64) - WHOLE_FROM_F64;
    let over = if near > size { 1.0 } else { 0.0 };
    near - over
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
