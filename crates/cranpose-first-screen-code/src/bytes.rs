//! The bytes of the wasm that this crate writes.

pub(crate) const UNREACHABLE: u8 = 0x00;
pub(crate) const BLOCK: u8 = 0x02;
pub(crate) const IF: u8 = 0x04;
pub(crate) const END: u8 = 0x0b;
pub(crate) const BR: u8 = 0x0c;
pub(crate) const BR_IF: u8 = 0x0d;
pub(crate) const BR_TABLE: u8 = 0x0e;
pub(crate) const CALL: u8 = 0x10;
pub(crate) const LOCAL_GET: u8 = 0x20;
pub(crate) const LOCAL_SET: u8 = 0x21;
pub(crate) const LOCAL_TEE: u8 = 0x22;
pub(crate) const I32_STORE8: u8 = 0x3a;
pub(crate) const I32_CONST: u8 = 0x41;
pub(crate) const I32_EQ: u8 = 0x46;
pub(crate) const FUNCTION_TYPE: u8 = 0x60;
pub(crate) const EMPTY: u8 = 0x40;

pub(crate) fn number(out: &mut Vec<u8>, value: usize) {
    groups(out, value, 0x80);
}

// `value` as a signed number, as constants and the types of blocks are
// written.
pub(crate) fn signed(out: &mut Vec<u8>, value: usize) {
    groups(out, value, 0x40);
}

// `value` in groups of seven bits, the lowest first, the last below `end`.
fn groups(out: &mut Vec<u8>, mut value: usize, end: usize) {
    while value >= end {
        out.push(value.to_le_bytes()[0] | 0x80);
        value >>= 7;
    }
    out.push(value.to_le_bytes()[0]);
}

pub(crate) fn with(out: &mut Vec<u8>, op: u8, value: usize) {
    out.push(op);
    number(out, value);
}

pub(crate) fn constant(out: &mut Vec<u8>, value: usize) {
    out.push(I32_CONST);
    signed(out, value);
}
