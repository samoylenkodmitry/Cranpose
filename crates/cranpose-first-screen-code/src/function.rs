//! One function's code: its operators, its frames and the branches that no
//! recorded run took.

use wasmparser::{
    FuncToValidate, FuncValidator, FuncValidatorAllocations, FunctionBody, Operator,
    ValidatorResources,
};

use crate::{
    Error,
    blocks::{self, Marks},
    sections::offset,
    types::{FunctionTypes, Type},
};

pub(crate) struct Frame {
    pub(crate) kind: FrameKind,
    pub(crate) parent: usize,
    pub(crate) opened: usize,
    pub(crate) results: Vec<Type>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameKind {
    Body,
    Block,
    Loop,
    If,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Exit {
    End(usize),
    Start(usize),
}

impl Exit {
    pub(crate) fn frame(self) -> usize {
        let (Self::End(frame) | Self::Start(frame)) = self;
        frame
    }
}

pub(crate) enum Code {
    Plain,
    Open(usize),
    Else(usize),
    End(usize),
    Br(usize),
    BrIf(usize),
    BrTable(Vec<usize>),
    Return,
    Trap,
    Get(usize),
    Set(usize),
    Tee(usize),
}

pub(crate) struct Op {
    pub(crate) code: Code,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

// A branch that no run took: the operators `from..to` of `frame`, whose
// `else` or `end` is `to`.
pub(crate) struct Branch {
    pub(crate) from: usize,
    pub(crate) to: usize,
    pub(crate) frame: usize,
    // What the frame's stack holds where the branch starts.
    pub(crate) operands: Vec<Type>,
    // Whether the branch runs on to the end of its frame.
    pub(crate) falls: bool,
}

pub(crate) struct Function {
    pub(crate) locals: Vec<Type>,
    pub(crate) frames: Vec<Frame>,
    pub(crate) ops: Vec<Op>,
    pub(crate) branches: Vec<Branch>,
}

impl Function {
    // Reads `body` and validates it. `None` for a function that never ran or
    // that has nothing to move.
    pub(crate) fn read(
        func: FuncToValidate<ValidatorResources>,
        body: &FunctionBody<'_>,
        types: &FunctionTypes,
        marks: &mut Marks<'_>,
    ) -> Result<Option<Self>, Error> {
        let signature = types.function(func.ty);
        let mut locals = signature.and_then(|ty| Type::all_of(ty.params()));
        let results = signature.and_then(|ty| Type::all_of(ty.results()));
        for entry in body.get_locals_reader()? {
            let (count, ty) = entry?;
            locals = locals.zip(Type::of(ty)).map(|(mut locals, ty)| {
                locals.extend(std::iter::repeat_n(ty, count as usize));
                locals
            });
        }
        let mut validator = func.into_validator(FuncValidatorAllocations::default());
        validator.read_locals(&mut body.get_binary_reader())?;
        let known = locals.is_some() && results.is_some();
        let body_frame = Frame {
            kind: FrameKind::Body,
            parent: 0,
            opened: 0,
            results: results.unwrap_or_default(),
        };
        let ran = marks.next_ran();
        let mut reader = Reader {
            validator,
            types,
            frames: vec![body_frame],
            open: vec![0],
            ops: Vec::new(),
            branches: Vec::new(),
            unrun: None,
            follows: known && ran,
        };
        let mut operators = body.get_operators_reader()?;
        while !operators.eof() {
            let start = operators.original_position();
            let op = operators.read()?;
            reader.read(&op, start, operators.original_position())?;
            if blocks::starts_after(&op) && !operators.eof() && !marks.next_ran() {
                reader.start_unrun();
            }
        }
        let Reader {
            frames,
            ops,
            branches,
            follows,
            ..
        } = reader;
        let moves = follows && !branches.is_empty();
        Ok(locals.filter(|_| moves).map(|locals| Self {
            locals,
            frames,
            ops,
            branches,
        }))
    }

    pub(crate) fn label(&self, frame: usize) -> Exit {
        if self.frames[frame].kind == FrameKind::Loop {
            Exit::Start(frame)
        } else {
            Exit::End(frame)
        }
    }

    pub(crate) fn values(&self, exit: Exit) -> &[Type] {
        match exit {
            Exit::End(frame) => &self.frames[frame].results,
            Exit::Start(_) => &[],
        }
    }

    pub(crate) fn holds(&self, branch: &Branch, frame: usize) -> bool {
        frame != 0 && (branch.from..branch.to).contains(&self.frames[frame].opened)
    }

    pub(crate) fn depth(&self, frame: usize, outer: usize) -> usize {
        std::iter::successors(Some(frame), |&frame| Some(self.frames[frame].parent))
            .take_while(|&frame| frame != outer)
            .count()
    }
}

struct Reader<'a> {
    validator: FuncValidator<ValidatorResources>,
    types: &'a FunctionTypes,
    frames: Vec<Frame>,
    // The frames around the operator being read, the innermost last.
    open: Vec<usize>,
    ops: Vec<Op>,
    branches: Vec<Branch>,
    // The branch without a mark being read, with the count of open frames
    // where it starts.
    unrun: Option<(usize, Branch)>,
    // Whether the function ran and holds only what this crate follows.
    follows: bool,
}

impl Reader<'_> {
    fn read(&mut self, op: &Operator<'_>, start: u64, end: u64) -> Result<(), Error> {
        if self.follows && matches!(op, Operator::Else | Operator::End) {
            self.end_unrun();
        }
        if self.follows {
            match self.code(op) {
                Some(code) => self.ops.push(Op {
                    code,
                    start: offset(start),
                    end: offset(end),
                }),
                None => self.follows = false,
            }
        }
        self.validator.op(start, op)?;
        Ok(())
    }

    fn start_unrun(&mut self) {
        if !self.follows || self.unrun.is_some() {
            return;
        }
        let Some(frame) = self
            .validator
            .get_control_frame(0)
            .filter(|frame| !frame.unreachable)
        else {
            return;
        };
        let held = self.validator.operand_stack_height() as usize - frame.height;
        let operand = |depth| {
            self.validator
                .get_operand_type(depth)
                .flatten()
                .and_then(Type::of)
        };
        if let Some(operands) = (0..held).rev().map(operand).collect() {
            let branch = Branch {
                from: self.ops.len(),
                to: 0,
                frame: self.top(),
                operands,
                falls: false,
            };
            self.unrun = Some((self.open.len(), branch));
        }
    }

    // The end of the frame being read is the end of the branch in it.
    fn end_unrun(&mut self) {
        let here = self.open.len();
        if let Some((_, mut branch)) = self.unrun.take_if(|(depth, _)| *depth == here) {
            branch.to = self.ops.len();
            branch.falls = self
                .validator
                .get_control_frame(0)
                .is_some_and(|frame| !frame.unreachable);
            self.branches.push(branch);
        }
    }

    fn top(&self) -> usize {
        self.open.last().copied().unwrap_or(0)
    }

    fn label(&self, depth: u32) -> Option<usize> {
        self.open.iter().rev().nth(depth as usize).copied()
    }

    // `None` for an operator that leaves its frame in a way that this crate
    // does not follow.
    fn code(&mut self, op: &Operator<'_>) -> Option<Code> {
        let (kind, ty) = match op {
            Operator::Block { blockty } => (FrameKind::Block, *blockty),
            Operator::Loop { blockty } => (FrameKind::Loop, *blockty),
            Operator::If { blockty } => (FrameKind::If, *blockty),
            Operator::Else => return Some(Code::Else(self.top())),
            Operator::End => return self.open.pop().map(Code::End),
            Operator::LocalGet { local_index } => return Some(Code::Get(*local_index as usize)),
            Operator::LocalSet { local_index } => return Some(Code::Set(*local_index as usize)),
            Operator::LocalTee { local_index } => return Some(Code::Tee(*local_index as usize)),
            _ => return self.jump(op),
        };
        let results = self.types.results(ty)?;
        self.frames.push(Frame {
            kind,
            parent: self.top(),
            opened: self.ops.len(),
            results,
        });
        self.open.push(self.frames.len() - 1);
        Some(Code::Open(self.frames.len() - 1))
    }

    fn jump(&self, op: &Operator<'_>) -> Option<Code> {
        match op {
            Operator::Br { relative_depth } => self.label(*relative_depth).map(Code::Br),
            Operator::BrIf { relative_depth } => self.label(*relative_depth).map(Code::BrIf),
            Operator::BrTable { targets } => {
                let depths = targets.targets().chain([Ok(targets.default())]);
                depths
                    .map(|depth| self.label(depth.ok()?))
                    .collect::<Option<_>>()
                    .map(Code::BrTable)
            }
            Operator::Return => Some(Code::Return),
            Operator::Unreachable => Some(Code::Trap),
            Operator::ReturnCall { .. }
            | Operator::ReturnCallIndirect { .. }
            | Operator::ReturnCallRef { .. }
            | Operator::BrOnNull { .. }
            | Operator::BrOnNonNull { .. }
            | Operator::BrOnCast { .. }
            | Operator::BrOnCastFail { .. }
            | Operator::Try { .. }
            | Operator::Catch { .. }
            | Operator::CatchAll
            | Operator::Delegate { .. }
            | Operator::Rethrow { .. }
            | Operator::Throw { .. }
            | Operator::ThrowRef
            | Operator::TryTable { .. } => None,
            _ => Some(Code::Plain),
        }
    }
}
