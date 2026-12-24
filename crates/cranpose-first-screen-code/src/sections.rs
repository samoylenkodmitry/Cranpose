//! The sections of a module, taken apart and put together again.

use std::{borrow::Cow, ops::Range};

use wasmparser::{BinaryReader, Parser, Payload};

use crate::{Error, bytes};

pub(crate) const TYPES: u8 = 1;
pub(crate) const FUNCTIONS: u8 = 3;
pub(crate) const MEMORIES: u8 = 5;
pub(crate) const EXPORTS: u8 = 7;
pub(crate) const DATA_COUNT: u8 = 12;
pub(crate) const CODE: u8 = 10;
pub(crate) const DATA: u8 = 11;

const ORDER: [u8; 13] = [
    TYPES, 2, FUNCTIONS, 4, MEMORIES, 13, 6, EXPORTS, 8, 9, DATA_COUNT, CODE, DATA,
];

const HEADER: usize = 8;

// How the names of the sections that hold offsets into the code begin.
const OF_CODE_OFFSETS: [&str; 3] = [".debug", "metadata.code.", "sourceMappingURL"];

pub(crate) fn holds_code_offsets(section: &str) -> bool {
    OF_CODE_OFFSETS.iter().any(|name| section.starts_with(name))
}

pub(crate) fn place(range: &Range<u64>) -> Range<usize> {
    offset(range.start)..offset(range.end)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "a module lies in memory, so each of its offsets fits"
)]
pub(crate) fn offset(position: u64) -> usize {
    position as usize
}

pub(crate) struct Sections<'a> {
    header: &'a [u8],
    all: Vec<(u8, Cow<'a, [u8]>)>,
}

impl<'a> Sections<'a> {
    pub(crate) fn read(wasm: &'a [u8]) -> Result<Self, Error> {
        let mut all = Vec::new();
        for payload in Parser::new(0).parse_all(wasm) {
            let payload = payload?;
            if let Payload::CustomSection(section) = &payload
                && holds_code_offsets(section.name())
            {
                return Err(Error::CodeOffsets(section.name().to_owned()));
            }
            if let Some((id, body)) = payload.as_section() {
                all.push((id, Cow::Borrowed(&wasm[place(&body)])));
            }
        }
        Ok(Self {
            header: &wasm[..HEADER],
            all,
        })
    }

    pub(crate) fn has(&self, id: u8) -> bool {
        self.all.iter().any(|(own, _)| *own == id)
    }

    // Adds `count` entries, written in `entries`, to the end of section `id`.
    pub(crate) fn append(&mut self, id: u8, count: usize, entries: &[u8]) -> Result<(), Error> {
        let at = self
            .all
            .iter()
            .position(|(own, _)| *own == id)
            .unwrap_or_else(|| self.open(id));
        let body = &self.all[at].1;
        let mut reader = BinaryReader::new(body, 0);
        let mut grown = Vec::with_capacity(body.len() + entries.len() + 5);
        bytes::number(&mut grown, reader.read_var_u32()? as usize + count);
        grown.extend_from_slice(&body[offset(reader.original_position())..]);
        grown.extend_from_slice(entries);
        self.all[at].1 = Cow::Owned(grown);
        Ok(())
    }

    fn open(&mut self, id: u8) -> usize {
        let rank = |id: u8| ORDER.iter().position(|&own| own == id);
        let later = |&(own, _): &(u8, Cow<'_, [u8]>)| rank(own) > rank(id);
        let at = self.all.iter().position(later).unwrap_or(self.all.len());
        self.all.insert(at, (id, Cow::Borrowed(&[0])));
        at
    }

    pub(crate) fn replace(&mut self, id: u8, body: Vec<u8>) {
        if let Some(section) = self.all.iter_mut().find(|(own, _)| *own == id) {
            section.1 = Cow::Owned(body);
        }
    }

    pub(crate) fn written(&self) -> Vec<u8> {
        let mut out = self.header.to_vec();
        for (id, body) in &self.all {
            bytes::with(&mut out, *id, body.len());
            out.extend_from_slice(body);
        }
        out
    }
}
