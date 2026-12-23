use wasmparser::{FunctionBody, Parser, Payload, TypeRef};

use crate::{
    Error, blocks, bytes,
    sections::{CODE, DATA, DATA_COUNT, EXPORTS, MEMORIES, Sections, offset, place},
};

/// The name under which a marked module exports the memory of its marks.
pub const MARKS_EXPORT: &str = "__cranposeFirstScreenCode";

// The marks follow the hash of the module that they belong to.
const HASH_BYTES: usize = 8;

pub(crate) fn hash(wasm: &[u8]) -> [u8; HASH_BYTES] {
    wasm.iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
        .to_le_bytes()
}

/// A copy of `wasm` that marks each block of its code that runs, in a memory
/// of its own, exported as [`MARKS_EXPORT`]. The bytes of that memory are what
/// [`move_branches`](crate::move_branches) reads. The marks of several runs
/// join with a bitwise or.
pub fn mark_blocks(wasm: &[u8]) -> Result<Vec<u8>, Error> {
    let mut sections = Sections::read(wasm)?;
    let mut code = Vec::with_capacity(wasm.len() * 2);
    let mut marker = Marker {
        memory: 0,
        next: HASH_BYTES,
    };
    for payload in Parser::new(0).parse_all(wasm) {
        match payload? {
            Payload::ImportSection(imports) => {
                for import in imports.into_imports() {
                    marker.memory += usize::from(matches!(import?.ty, TypeRef::Memory(_)));
                }
            }
            Payload::MemorySection(memories) => marker.memory += memories.count() as usize,
            Payload::CodeSectionStart { count, .. } => bytes::number(&mut code, count as usize),
            Payload::CodeSectionEntry(body) => {
                let marked = marker.marked(wasm, &body)?;
                bytes::number(&mut code, marked.len());
                code.extend(marked);
            }
            _ => {}
        }
    }
    sections.replace(CODE, code);
    let Marker { memory, next } = marker;
    let mut entry = vec![0];
    bytes::number(&mut entry, next.div_ceil(1 << 16));
    sections.append(MEMORIES, 1, &entry)?;
    entry.clear();
    bytes::number(&mut entry, MARKS_EXPORT.len());
    entry.extend_from_slice(MARKS_EXPORT.as_bytes());
    bytes::with(&mut entry, 2, memory);
    sections.append(EXPORTS, 1, &entry)?;
    entry.clear();
    bytes::with(&mut entry, 2, memory);
    bytes::constant(&mut entry, 0);
    bytes::with(&mut entry, bytes::END, HASH_BYTES);
    entry.extend(hash(wasm));
    sections.append(DATA, 1, &entry)?;
    if sections.has(DATA_COUNT) {
        sections.append(DATA_COUNT, 1, &[])?;
    }
    Ok(sections.written())
}

struct Marker {
    memory: usize,
    next: usize,
}

impl Marker {
    fn marked(&mut self, wasm: &[u8], body: &FunctionBody<'_>) -> Result<Vec<u8>, Error> {
        let whole = place(&body.range());
        let mut operators = body.get_operators_reader()?;
        let mut from = offset(operators.original_position());
        let mut out = wasm[whole.start..from].to_vec();
        self.mark(&mut out);
        while !operators.eof() {
            let op = operators.read()?;
            if blocks::starts_after(&op) && !operators.eof() {
                let to = offset(operators.original_position());
                out.extend_from_slice(&wasm[from..to]);
                self.mark(&mut out);
                from = to;
            }
        }
        out.extend_from_slice(&wasm[from..whole.end]);
        Ok(out)
    }

    fn mark(&mut self, out: &mut Vec<u8>) {
        bytes::constant(out, 0);
        bytes::constant(out, 1);
        // Bit 6 of the alignment says that the index of the memory follows.
        out.extend([bytes::I32_STORE8, 0x40]);
        bytes::number(out, self.memory);
        bytes::number(out, self.next);
        self.next += 1;
    }
}
