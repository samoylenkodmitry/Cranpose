//! The types of values and of functions.

use std::collections::BTreeMap;

use wasmparser::{BlockType, CompositeInnerType, FuncType, RecGroup, RefType, ValType};

use crate::bytes::{self, signed};

// A type that every module spells with the same byte.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Type(u8);

impl Type {
    pub(crate) const I32: Self = Self(0x7f);

    // `None` for a reference that its module declares.
    pub(crate) fn of(ty: ValType) -> Option<Self> {
        Some(Self(match ty {
            ValType::I32 => 0x7f,
            ValType::I64 => 0x7e,
            ValType::F32 => 0x7d,
            ValType::F64 => 0x7c,
            ValType::V128 => 0x7b,
            ValType::Ref(RefType::FUNCREF) => 0x70,
            ValType::Ref(RefType::EXTERNREF) => 0x6f,
            ValType::Ref(_) => return None,
        }))
    }

    pub(crate) fn all_of(types: &[ValType]) -> Option<Vec<Self>> {
        types.iter().copied().map(Self::of).collect()
    }

    // `types` as the locals of a function, equal neighbours in one entry.
    pub(crate) fn write_locals(types: &[Self], out: &mut Vec<u8>) {
        bytes::number(out, types.chunk_by(PartialEq::eq).count() as u32);
        for run in types.chunk_by(PartialEq::eq) {
            bytes::number(out, run.len() as u32);
            out.push(run[0].0);
        }
    }

    pub(crate) fn write_local(self, out: &mut Vec<u8>) {
        out.extend([1, self.0]);
    }

    fn write_list(types: &[Self], out: &mut Vec<u8>) {
        bytes::number(out, types.len() as u32);
        out.extend(types.iter().map(|ty| ty.0));
    }
}

// The types of the module by their index, with those that the moved branches
// add.
#[derive(Default)]
pub(crate) struct FunctionTypes {
    read: Vec<Option<FuncType>>,
    known: BTreeMap<(Vec<Type>, Vec<Type>), u32>,
    // How many were added, written into `added`.
    pub(crate) more: u32,
    pub(crate) added: Vec<u8>,
}

impl FunctionTypes {
    pub(crate) fn read(&mut self, group: &RecGroup) {
        for ty in group.types() {
            let index = self.read.len() as u32;
            let CompositeInnerType::Func(ty) = &ty.composite_type.inner else {
                self.read.push(None);
                continue;
            };
            if let (Some(params), Some(results)) =
                (Type::all_of(ty.params()), Type::all_of(ty.results()))
            {
                self.known.entry((params, results)).or_insert(index);
            }
            self.read.push(Some(ty.clone()));
        }
    }

    pub(crate) fn function(&self, index: u32) -> Option<&FuncType> {
        self.read.get(index as usize)?.as_ref()
    }

    // The results of a block of type `ty`; `None` for a block that takes
    // operands.
    pub(crate) fn results(&self, ty: BlockType) -> Option<Vec<Type>> {
        match ty {
            BlockType::Empty => Some(Vec::new()),
            BlockType::Type(ty) => Some(vec![Type::of(ty)?]),
            BlockType::FuncType(index) => {
                let ty = self.function(index)?;
                if ty.params().is_empty() {
                    Type::all_of(ty.results())
                } else {
                    None
                }
            }
        }
    }

    pub(crate) fn index(&mut self, params: Vec<Type>, results: Vec<Type>) -> u32 {
        let next = self.read.len() as u32 + self.more;
        let ty = (params, results);
        if let Some(&index) = self.known.get(&ty) {
            return index;
        }
        self.added.push(bytes::FUNCTION_TYPE);
        Type::write_list(&ty.0, &mut self.added);
        Type::write_list(&ty.1, &mut self.added);
        self.known.insert(ty, next);
        self.more += 1;
        next
    }

    pub(crate) fn write_block(&mut self, results: &[Type], out: &mut Vec<u8>) {
        out.push(bytes::BLOCK);
        match results {
            [] => out.push(bytes::EMPTY),
            [one] => out.push(one.0),
            more => signed(out, self.index(Vec::new(), more.to_vec())),
        }
    }
}
