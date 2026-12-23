use std::ops::Range;

use wasmparser::{BinaryReader, Parser, Payload, ValidPayload, Validator};

use crate::{
    Error,
    blocks::Marks,
    bytes,
    function::Function,
    live::Live,
    mark::hash,
    outline::Outline,
    sections::{CODE, FUNCTIONS, Sections, TYPES, place},
    types::{FunctionTypes, Type},
};

// The least that is worth a call: a branch of fewer bytes costs the browser
// less time than the function that it would become.
const LEAST_BYTES: usize = 64;

/// A module with its branches moved.
#[derive(Debug, Default)]
pub struct Moved {
    /// The module.
    pub wasm: Vec<u8>,
    /// How many branches moved.
    pub branches: usize,
    /// How many bytes of code moved.
    pub bytes: usize,
}

/// `wasm` with every branch that `marks` does not name in a function of its
/// own, called from the branch's place. `marks` is the memory that a run of
/// the copy written by [`mark_blocks`](crate::mark_blocks) filled. A branch
/// that the call would not make much smaller stays. A function holding what
/// this crate does not follow, such as a tail call or an exception, stays as
/// it is.
pub fn move_branches(wasm: &[u8], marks: &[u8]) -> Result<Moved, Error> {
    let mut marks = Marks::of(marks.strip_prefix(&hash(wasm)).ok_or(Error::OtherModule)?);
    let mut sections = Sections::read(wasm)?;
    let mut module = Module {
        wasm,
        first_added: 0,
        types: FunctionTypes::default(),
        added: Added::default(),
    };
    let mut moved = Moved::default();
    let mut code = Vec::with_capacity(wasm.len());
    let mut functions = 0;
    let mut validator = Validator::new();
    for payload in Parser::new(0).parse_all(wasm) {
        let payload = payload?;
        match &payload {
            Payload::TypeSection(groups) => {
                for group in groups.clone() {
                    module.types.read(&group?);
                }
            }
            Payload::CodeSectionStart { count, .. } => functions = *count,
            _ => {}
        }
        if let ValidPayload::Func(func, body) = validator.payload(&payload)? {
            if code.is_empty() {
                module.first_added = func.index + functions;
            }
            let whole = place(&body.range());
            match Function::read(func, &body, &module.types, &mut marks)? {
                Some(function) => {
                    let body = module.without_branches(&function, whole, &mut moved);
                    bytes::number(&mut code, body.len() as u32);
                    code.extend(body);
                }
                None => {
                    bytes::number(&mut code, whole.len() as u32);
                    code.extend_from_slice(&wasm[whole]);
                }
            }
        }
    }
    let Module { types, added, .. } = module;
    if moved.branches > 0 {
        sections.append(TYPES, types.more, &types.added)?;
        sections.append(FUNCTIONS, moved.branches as u32, &added.types)?;
        let mut all = Vec::with_capacity(code.len() + added.bodies.len() + 5);
        bytes::number(&mut all, functions + moved.branches as u32);
        all.extend(code);
        all.extend(added.bodies);
        sections.replace(CODE, all);
    }
    moved.wasm = sections.written();
    Validator::new()
        .validate_all(&moved.wasm)
        .map_err(Error::Moved)?;
    Ok(moved)
}

struct Module<'a> {
    wasm: &'a [u8],
    // The index of the first function that a branch becomes.
    first_added: u32,
    types: FunctionTypes,
    added: Added,
}

// The functions that the moved branches became: the indexes of their types
// and their code, as the module's sections hold them.
#[derive(Default)]
struct Added {
    types: Vec<u8>,
    bodies: Vec<u8>,
}

impl Module<'_> {
    // The code of `function`, which stands at `whole`, with calls in the place
    // of its branches.
    fn without_branches(
        &mut self,
        function: &Function,
        whole: Range<usize>,
        moved: &mut Moved,
    ) -> Vec<u8> {
        let live = Live::of(function);
        let start = function.ops[0].start;
        let mut extra: Vec<Type> = Vec::new();
        let mut code = Vec::with_capacity(whole.len());
        let mut from = start;
        for branch in &function.branches {
            let place = function.ops[branch.from].start..function.ops[branch.to].start;
            if place.len() < LEAST_BYTES {
                continue;
            }
            let outline = Outline::of(function, &live, branch);
            let index = self.first_added + moved.branches as u32;
            let call = outline.call(
                index,
                (function.locals.len() + extra.len()) as u32,
                &mut self.types,
            );
            if call.len() * 4 > place.len() {
                continue;
            }
            code.extend_from_slice(&self.wasm[from..place.start]);
            code.extend(call);
            from = place.end;
            extra.extend(outline.extra());
            let body = outline.body(self.wasm, &mut self.types);
            bytes::number(&mut self.added.types, outline.ty(&mut self.types));
            bytes::number(&mut self.added.bodies, body.len() as u32);
            self.added.bodies.extend(body);
            moved.branches += 1;
            moved.bytes += place.len();
        }
        code.extend_from_slice(&self.wasm[from..whole.end]);
        let mut declared = BinaryReader::new(&self.wasm[whole.start..start], 0);
        let entries = declared.read_var_u32().unwrap_or(0);
        let kept = whole.start + declared.original_position() as usize;
        let mut out = Vec::with_capacity(code.len() + start - kept + 5 + extra.len() * 2);
        bytes::number(&mut out, entries + extra.len() as u32);
        out.extend_from_slice(&self.wasm[kept..start]);
        extra.iter().for_each(|&ty| ty.write_local(&mut out));
        out.extend(code);
        out
    }
}
