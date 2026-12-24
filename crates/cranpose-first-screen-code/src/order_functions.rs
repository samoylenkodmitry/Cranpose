use std::convert::Infallible;

use wasm_encoder::{
    CodeSection, FunctionSection, IndirectNameMap, Module, NameMap, NameSection,
    reencode::{self, Reencode, utils},
};
use wasmparser::{
    CodeSectionReader, FunctionSectionReader, Name, Operator, Parser, Payload, TypeRef, Validator,
};

use crate::{Error, alike, sections::holds_code_offsets};

/// `wasm` with its functions in an order in which alike ones are neighbors, so
/// it compresses better. The linker leaves the copies of a generic function
/// for other types far apart, and gzip looks for text that it saw only in the
/// last 32 KB. The module does the same work: the calls, exports and tables
/// name each function by its new number.
///
/// This is the last step on a module. An optimizer such as `wasm-opt` sorts
/// the functions again.
pub fn order_functions(wasm: &[u8]) -> Result<Vec<u8>, Error> {
    Validator::new().validate_all(wasm)?;
    let mut imported = 0;
    let mut bodies = Vec::new();
    let mut calls = Vec::new();
    for payload in Parser::new(0).parse_all(wasm) {
        match payload? {
            Payload::ImportSection(imports) => {
                for import in imports.into_imports() {
                    let of_function =
                        matches!(import?.ty, TypeRef::Func(_) | TypeRef::FuncExact(_));
                    imported += usize::from(of_function);
                }
            }
            Payload::CodeSectionStart { count, .. } => calls = vec![0; imported + count as usize],
            Payload::CodeSectionEntry(body) => {
                bodies.push(body.as_bytes());
                for op in body.get_operators_reader()? {
                    if let Operator::Call { function_index } = op? {
                        calls[function_index as usize] += 1;
                    }
                }
            }
            Payload::CustomSection(section) if holds_code_offsets(section.name()) => {
                return Err(Error::CodeOffsets(section.name().to_owned()));
            }
            _ => {}
        }
    }
    let order = alike::order(&bodies, calls.get(imported..).unwrap_or_default());
    let mut numbers: Vec<u32> = (0..).take(imported + order.len()).collect();
    for (number, &function) in (0..).skip(imported).zip(&order) {
        numbers[imported + function] = number;
    }
    let mut module = Module::new();
    Ordered { order, numbers }.parse_core_module(&mut module, Parser::new(0), wasm)?;
    let ordered = module.finish();
    Validator::new()
        .validate_all(&ordered)
        .map_err(Error::Written)?;
    Ok(ordered)
}

// Writes a module again with its functions in another order.
struct Ordered {
    // Which of the module's own functions stands at each place.
    order: Vec<usize>,
    // The new number of each function, imported ones included.
    numbers: Vec<u32>,
}

type Written<T = ()> = Result<T, reencode::Error>;

impl Ordered {
    // `named`, which tells something of each function, in the order of the new
    // numbers. A name of a function that the module does not have goes away.
    fn by_number<T>(
        &self,
        named: impl IntoIterator<Item = wasmparser::Result<(u32, T)>>,
    ) -> wasmparser::Result<Vec<(u32, T)>> {
        let named: Vec<(u32, T)> = named.into_iter().collect::<Result<_, _>>()?;
        let mut named: Vec<(u32, T)> = named
            .into_iter()
            .filter_map(|(function, name)| Some((*self.numbers.get(function as usize)?, name)))
            .collect();
        named.sort_unstable_by_key(|&(number, _)| number);
        Ok(named)
    }

    fn in_functions(&self, names: wasmparser::IndirectNameMap<'_>) -> Written<IndirectNameMap> {
        let named = names
            .into_iter()
            .map(|of| of.map(|of| (of.index, of.names)));
        let mut ordered = IndirectNameMap::new();
        for (number, names) in self.by_number(named)? {
            ordered.append(number, &utils::name_map(names, Ok)?);
        }
        Ok(ordered)
    }
}

impl Reencode for Ordered {
    type Error = Infallible;

    fn function_index(&mut self, function: u32) -> Written<u32> {
        Ok(self.numbers[function as usize])
    }

    fn parse_function_section(
        &mut self,
        functions: &mut FunctionSection,
        section: FunctionSectionReader<'_>,
    ) -> Written {
        let types: Vec<u32> = section.into_iter().collect::<Result<_, _>>()?;
        for &function in &self.order {
            functions.function(types[function]);
        }
        Ok(())
    }

    fn parse_code_section(
        &mut self,
        code: &mut CodeSection,
        section: CodeSectionReader<'_>,
    ) -> Written {
        let bodies: Vec<_> = section.into_iter().collect::<Result<_, _>>()?;
        for place in 0..bodies.len() {
            self.parse_function_body(code, bodies[self.order[place]].clone())?;
        }
        Ok(())
    }

    // The names of functions, and of what is in them, stand in the order of the
    // functions.
    fn parse_custom_name_subsection(
        &mut self,
        names: &mut NameSection,
        section: Name<'_>,
    ) -> Written {
        match section {
            Name::Function(functions) => {
                let named = functions
                    .into_iter()
                    .map(|of| of.map(|of| (of.index, of.name)));
                let mut ordered = NameMap::new();
                for (number, name) in self.by_number(named)? {
                    ordered.append(number, name);
                }
                names.functions(&ordered);
            }
            Name::Local(locals) => names.locals(&self.in_functions(locals)?),
            Name::Label(labels) => names.labels(&self.in_functions(labels)?),
            other => utils::parse_custom_name_subsection(self, names, other)?,
        }
        Ok(())
    }
}
