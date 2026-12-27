//! Names the colours of the encoder's frames in the H.264 SPS that an encoder wrote.
//!
//! OpenH264 and the encoders of some phones leave the colours out or write wrong ones, whatever
//! they are told, so the sequence parameter set gets them here on every platform.

use super::sps::{BitReader, skip_h264_to_vui, skip_vui_aspect_and_overscan};

const NAL_IDR_SLICE: u8 = 5;
const NAL_SPS: u8 = 7;
const VIDEO_FORMAT_UNSPECIFIED: u32 = 5;
const FULL_RANGE: bool = true;
// ITU-T H.273 codes. sRGB pixels and camera frames have the primaries and, nearly, the transfer
// function of BT.709, and both reach the encoder through the matrix of BT.601.
const PRIMARIES_BT709: u32 = 1;
const TRANSFER_BT709: u32 = 1;
const MATRIX_BT601: u32 = 6;

// Rewrites the SPS of the Annex-B `access_unit`, so that it names full-range BT.601 samples. An
// access unit without an SPS that this module can read stays as it is.
pub(crate) fn name_h264_colors(access_unit: &mut Vec<u8>) {
    if let Some(sps) = find_sps(access_unit)
        && let Some(named) = with_colors(&access_unit[sps.clone()])
    {
        access_unit.splice(sps, named);
    }
}

// The bytes of the SPS after its start code. It stands before the first slice.
fn find_sps(access_unit: &[u8]) -> Option<std::ops::Range<usize>> {
    let start_code = |from: usize| {
        access_unit[from..]
            .windows(3)
            .position(|bytes| bytes == [0, 0, 1])
            .map(|at| from + at)
    };
    let mut start = start_code(0)? + 3;
    loop {
        match access_unit.get(start)? & 0x1F {
            1..=NAL_IDR_SLICE => return None,
            NAL_SPS => break,
            _ => start = start_code(start)? + 3,
        }
    }
    let mut end = start_code(start).unwrap_or(access_unit.len());
    // The zero before a start code of four bytes belongs to that code.
    while access_unit[end - 1] == 0 {
        end -= 1;
    }
    Some(start..end)
}

fn with_colors(nal: &[u8]) -> Option<Vec<u8>> {
    let (&header, payload) = nal.split_first()?;
    let mut reader = BitReader::new(payload);
    skip_h264_to_vui(&mut reader)?;
    let mut writer = BitWriter::default();
    writer.copy(&mut BitReader::new(payload), reader.bits_read())?;
    writer.push(1, 1);
    if reader.read_flag()? {
        let vui = reader.bits_read();
        skip_vui_aspect_and_overscan(&mut reader)?;
        let mut from_vui = BitReader::new(payload);
        from_vui.skip_bits(vui)?;
        writer.copy(&mut from_vui, reader.bits_read() - vui)?;
        writer.push_signal_type();
        if reader.read_flag()? {
            reader.skip_bits(4)?;
            if reader.read_flag()? {
                reader.skip_bits(24)?;
            }
        }
        while let Some(bit) = reader.read_bit() {
            writer.push(u32::from(bit), 1);
        }
        writer.drop_padding();
    } else {
        writer.push(0, 2);
        writer.push_signal_type();
        // No chroma location, timing, NAL and VCL buffer model, picture structure or limits.
        writer.push(0, 6);
        writer.push(1, 1);
    }
    Some(writer.into_nal(header))
}

#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    len: usize,
}

impl BitWriter {
    fn push(&mut self, value: u32, count: u8) {
        for shift in (0..count).rev() {
            let at = self.len % 8;
            if at == 0 {
                self.bytes.push(0);
            }
            if (value >> shift) & 1 == 1
                && let Some(last) = self.bytes.last_mut()
            {
                *last |= 0x80 >> at;
            }
            self.len += 1;
        }
    }

    fn copy(&mut self, from: &mut BitReader<'_>, count: usize) -> Option<()> {
        for _ in 0..count {
            self.push(u32::from(from.read_bit()?), 1);
        }
        Some(())
    }

    fn push_signal_type(&mut self) {
        self.push(1, 1);
        self.push(VIDEO_FORMAT_UNSPECIFIED, 3);
        self.push(u32::from(FULL_RANGE), 1);
        self.push(1, 1);
        self.push(PRIMARIES_BT709, 8);
        self.push(TRANSFER_BT709, 8);
        self.push(MATRIX_BT601, 8);
    }

    // The bits that fill the last byte move, so the zero bytes after the stop bit go.
    fn drop_padding(&mut self) {
        while self.bytes.last() == Some(&0) {
            self.bytes.pop();
        }
    }

    // Puts a 3 before each byte that would read as a part of a start code.
    fn into_nal(self, header: u8) -> Vec<u8> {
        let mut nal = Vec::with_capacity(self.bytes.len() + 2);
        nal.push(header);
        let mut zeros = 0;
        for byte in self.bytes {
            if zeros == 2 && byte <= 3 {
                nal.push(3);
                zeros = 0;
            }
            nal.push(byte);
            zeros = if byte == 0 { zeros + 1 } else { 0 };
        }
        nal
    }
}

#[cfg(test)]
#[path = "tests/sps_colors_tests.rs"]
mod tests;
