use std::{convert::Infallible, thread};

use miniz_oxide::deflate::compress_to_vec;
use wasm_encoder::{
    CodeSection, FunctionSection, IndirectNameMap, Module, NameMap, NameSection,
    reencode::{self, Reencode, utils},
};
use wasmparser::{
    CodeSectionReader, FunctionSectionReader, Name, Operator, Parser, Payload, TypeRef, Validator,
};

use crate::{Error, alike::Runs, sections::holds_code_offsets};

// How many orders are tried side by side. Each has a start of its own. The
// compressed sizes of a page of 2 MB differ by up to 4 KB from start to start.
// The smallest one of eight differs by 0.4 to 1.4 KB between sets of starts.
const STARTS: usize = 8;

/// `wasm` with its functions in an order in which alike ones are neighbors, so
/// it compresses better. The linker leaves the copies of a generic function
/// for other types far apart, and gzip looks for text that it saw only in the
/// last 32 KB. The module does the same work: the calls, exports and tables
/// name each function by its new number.
///
/// This is the last step on a module. An optimizer such as `wasm-opt` sorts
/// the functions again.
pub fn order_functions(wasm: &[u8]) -> Result<Vec<u8>, Error> {
    order(wasm, DebugNames::Keep)
}

/// Orders a release module like [`order_functions`] and drops its optional
/// `name` section. Imports and exports retain their public names.
pub fn order_for_download(wasm: &[u8]) -> Result<Vec<u8>, Error> {
    order(wasm, DebugNames::Strip)
}

#[derive(Clone, Copy)]
enum DebugNames {
    Keep,
    Strip,
}

fn order(wasm: &[u8], names: DebugNames) -> Result<Vec<u8>, Error> {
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
    let runs = Runs::read(&bodies, calls.get(imported..).unwrap_or_default());
    let ordered = smallest(wasm, imported, &runs, names)?;
    Validator::new()
        .validate_all(&ordered)
        .map_err(Error::Written)?;
    Ok(ordered)
}

// The smallest download among the orders of `wasm`, whose functions of its own
// stand after `imported` others.
fn smallest(wasm: &[u8], imported: usize, runs: &Runs<'_>, names: DebugNames) -> Written<Vec<u8>> {
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let mut tried: Vec<Written<Compressed>> = Vec::new();
    tried.resize_with(STARTS, || Ok(Compressed::default()));
    thread::scope(|scope| {
        for (start, tried) in (0..).zip(&mut tried) {
            scope.spawn(move || {
                let order = runs.order(start, threads.div_ceil(STARTS));
                *tried = Ordered::new(order, imported, names).write(wasm);
            });
        }
    });
    let tried = tried.into_iter().collect::<Written<Vec<Compressed>>>()?;
    let smallest = tried.into_iter().min_by_key(|tried| tried.size);
    Ok(smallest.unwrap_or_default().module)
}

// A module and the size of its download.
#[derive(Default)]
struct Compressed {
    module: Vec<u8>,
    size: usize,
}

// Writes a module again with its functions in another order.
struct Ordered {
    names: DebugNames,
    // Which of the module's own functions stands at each place.
    order: Vec<usize>,
    // The new number of each function, imported ones included.
    numbers: Vec<u32>,
}

type Written<T = ()> = Result<T, reencode::Error>;

impl Ordered {
    // `order` for the functions of a module that stand after `imported` others.
    fn new(order: Vec<usize>, imported: usize, names: DebugNames) -> Self {
        let mut numbers: Vec<u32> = (0..).take(imported + order.len()).collect();
        for (number, &function) in (0..).skip(imported).zip(&order) {
            numbers[imported + function] = number;
        }
        Self {
            order,
            numbers,
            names,
        }
    }

    fn write(mut self, wasm: &[u8]) -> Written<Compressed> {
        let mut module = Module::new();
        self.parse_core_module(&mut module, Parser::new(0), wasm)?;
        let module = module.finish();
        let size = compress_to_vec(&module, 9).len();
        Ok(Compressed { module, size })
    }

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

    fn parse_custom_section(
        &mut self,
        module: &mut Module,
        section: wasmparser::CustomSectionReader<'_>,
    ) -> Written {
        if matches!(self.names, DebugNames::Strip) && section.name() == "name" {
            return Ok(());
        }
        utils::parse_custom_section(self, module, section)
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
