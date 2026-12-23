//! A branch as a function of its own, with the call that takes its place.

use crate::{
    bytes::{self, with},
    function::{Branch, Code, Exit, Function},
    live::{Live, Locals},
    types::{FunctionTypes, Type},
};

pub(crate) struct Outline<'a> {
    function: &'a Function,
    branch: &'a Branch,
    // The end of the branch's own frame first, when the branch gets there.
    exits: Vec<Exit>,
    // The locals that the call passes in and those that it takes back.
    given: Vec<u32>,
    back: Vec<u32>,
    used: Vec<u32>,
    slots: Slots,
}

// The values with which the exits of a branch leave, laid over each other by
// type.
#[derive(Default)]
struct Slots {
    types: Vec<Type>,
    // By exit, the slot of each of its values.
    of: Vec<Vec<u32>>,
}

impl Slots {
    fn add(&mut self, values: &[Type]) {
        let mut taken = vec![false; self.types.len()];
        let mut slot = |&ty: &Type| {
            let free = (0..self.types.len()).find(|&at| !taken[at] && self.types[at] == ty);
            let at = free.unwrap_or_else(|| {
                self.types.push(ty);
                taken.push(false);
                self.types.len() - 1
            });
            taken[at] = true;
            at as u32
        };
        self.of.push(values.iter().map(&mut slot).collect());
    }

    fn count(&self) -> u32 {
        self.types.len() as u32
    }
}

impl<'a> Outline<'a> {
    pub(crate) fn of(function: &'a Function, live: &Live, branch: &'a Branch) -> Self {
        let none = Locals::none(function.locals.len());
        let own_end = Exit::End(branch.frame);
        let mut exits: Vec<Exit> = Vec::new();
        if branch.falls {
            exits.push(own_end);
        }
        let (mut used, mut written) = (none.clone(), none.clone());
        let ops = &function.ops[branch.from..branch.to];
        for op in ops {
            match &op.code {
                Code::Get(local) => used.add(*local),
                Code::Set(local) | Code::Tee(local) => {
                    used.add(*local);
                    written.add(*local);
                }
                code => {
                    for frame in jumps(code)
                        .iter()
                        .filter(|&&frame| !function.holds(branch, frame))
                    {
                        let exit = function.label(*frame);
                        if !exits.contains(&exit) {
                            exits.push(exit);
                        }
                    }
                }
            }
        }
        if let Some(at) = exits.iter().position(|&exit| exit == own_end) {
            exits.swap(0, at);
        }
        let mut back = none;
        for exit in &exits {
            back.join(live.at(*exit));
        }
        back.keep(&written);
        let mut slots = Slots::default();
        exits
            .iter()
            .for_each(|exit| slots.add(function.values(*exit)));
        Self {
            function,
            branch,
            exits,
            given: given(function, live, branch, &back).iter().collect(),
            back: back.iter().collect(),
            used: used.iter().collect(),
            slots,
        }
    }

    // The type of the function. With several exits its first result is the
    // number of the one that it took and the slots follow.
    pub(crate) fn ty(&self, types: &mut FunctionTypes) -> u32 {
        let local = |&local: &u32| self.function.locals[local as usize];
        let mut params = self.branch.operands.clone();
        params.extend(self.given.iter().map(local));
        let mut results = Vec::new();
        if self.exits.len() > 1 {
            results.push(Type::I32);
        }
        results.extend(&self.slots.types);
        results.extend(self.back.iter().map(local));
        types.index(params, results)
    }

    // The locals that the call adds to the function in which it stands: the
    // slots and the number of the exit.
    pub(crate) fn extra(&self) -> impl Iterator<Item = Type> {
        let needed = self.exits.len() > 1 && !self.slots.types.is_empty();
        self.slots
            .types
            .iter()
            .copied()
            .chain([Type::I32])
            .filter(move |_| needed)
    }

    pub(crate) fn body(&self, source: &[u8], types: &mut FunctionTypes) -> Vec<u8> {
        let operands = self.branch.operands.len() as u32;
        let mut places = vec![None; self.function.locals.len()];
        let mut next = operands;
        let mut own = Vec::new();
        for &local in &self.given {
            places[local as usize] = Some(next);
            next += 1;
        }
        let mut rest = self.used.clone();
        rest.retain(|&local| places[local as usize].is_none());
        rest.sort_by_key(|&local| self.function.locals[local as usize]);
        for local in rest {
            places[local as usize] = Some(next);
            own.push(self.function.locals[local as usize]);
            next += 1;
        }
        let first_slot = next;
        let many = self.exits.len() > 1;
        if many {
            own.extend(&self.slots.types);
        }
        let mut out = Vec::new();
        Type::write_locals(&own, &mut out);
        if many {
            types.write_block(&[Type::I32], &mut out);
        }
        for exit in self.exits.iter().rev() {
            types.write_block(self.function.values(*exit), &mut out);
        }
        (0..operands).for_each(|operand| with(&mut out, bytes::LOCAL_GET, operand));
        self.write_ops(source, &places, &mut out);
        if !self.branch.falls {
            // Clears what code after the last jump, which never runs, holds.
            out.push(bytes::UNREACHABLE);
        }
        for (at, slots) in (0_u32..).zip(&self.slots.of) {
            out.push(bytes::END);
            if many {
                slots
                    .iter()
                    .rev()
                    .for_each(|slot| with(&mut out, bytes::LOCAL_SET, first_slot + slot));
                bytes::constant(&mut out, at);
                let left = self.exits.len() as u32 - 1 - at;
                if left > 0 {
                    with(&mut out, bytes::BR, left);
                }
            }
        }
        if many {
            out.push(bytes::END);
            (0..self.slots.count())
                .for_each(|slot| with(&mut out, bytes::LOCAL_GET, first_slot + slot));
        }
        for &local in &self.back {
            write_local(&mut out, bytes::LOCAL_GET, &places, local);
        }
        out.push(bytes::END);
        out
    }

    // The branch's operators, with the locals in their new places and each
    // jump out of the branch turned to the block of its exit.
    fn write_ops(&self, source: &[u8], places: &[Option<u32>], out: &mut Vec<u8>) {
        let mut inner: Vec<usize> = Vec::new();
        let label = |inner: &[usize], to: usize| {
            let own = inner.iter().rev().position(|&frame| frame == to);
            own.unwrap_or_else(|| {
                let exit = self.function.label(to);
                inner.len()
                    + self
                        .exits
                        .iter()
                        .take_while(|&&other| other != exit)
                        .count()
            }) as u32
        };
        for op in &self.function.ops[self.branch.from..self.branch.to] {
            match &op.code {
                Code::Get(local) => write_local(out, bytes::LOCAL_GET, places, *local),
                Code::Set(local) => write_local(out, bytes::LOCAL_SET, places, *local),
                Code::Tee(local) => write_local(out, bytes::LOCAL_TEE, places, *local),
                Code::Br(to) => with(out, bytes::BR, label(&inner, *to)),
                Code::BrIf(to) => with(out, bytes::BR_IF, label(&inner, *to)),
                Code::Return => with(out, bytes::BR, label(&inner, 0)),
                Code::BrTable(to) => {
                    with(out, bytes::BR_TABLE, to.len() as u32 - 1);
                    to.iter()
                        .for_each(|&to| bytes::number(out, label(&inner, to)));
                }
                code => {
                    match code {
                        Code::Open(frame) => inner.push(*frame),
                        Code::End(_) => drop(inner.pop()),
                        _ => {}
                    }
                    out.extend_from_slice(&source[op.start..op.end]);
                }
            }
        }
    }

    // The call of function `index` in the branch's place: the locals in, the
    // function, the locals back, then the way on to the exit that it took.
    // The function around it gets the locals of `extra` from `first_extra` on.
    pub(crate) fn call(&self, index: u32, first_extra: u32, types: &mut FunctionTypes) -> Vec<u8> {
        let mut out = Vec::new();
        self.given
            .iter()
            .for_each(|&local| with(&mut out, bytes::LOCAL_GET, local));
        with(&mut out, bytes::CALL, index);
        self.back
            .iter()
            .rev()
            .for_each(|&local| with(&mut out, bytes::LOCAL_SET, local));
        match self.exits.len() {
            0 => out.push(bytes::UNREACHABLE),
            1 => self.write_last_jump(&mut out),
            2 if self.slots.types.is_empty() => {
                with(&mut out, bytes::BR_IF, self.label(1));
                self.write_last_jump(&mut out);
            }
            _ if self.slots.types.is_empty() => self.write_table(types, &mut out),
            _ => self.write_values(first_extra, &mut out),
        }
        out
    }

    fn label(&self, at: usize) -> u32 {
        self.function
            .depth(self.branch.frame, self.exits[at].frame())
    }

    // Whether the code after the branch follows on its first exit.
    fn goes_on(&self) -> bool {
        self.exits[0] == Exit::End(self.branch.frame)
    }

    fn write_last_jump(&self, out: &mut Vec<u8>) {
        if !self.goes_on() {
            with(out, bytes::BR, self.label(0));
        }
    }

    // Jumps by the number of the exit on the stack, no exit having values.
    fn write_table(&self, types: &mut FunctionTypes, out: &mut Vec<u8>) {
        let around = u32::from(self.goes_on());
        if self.goes_on() {
            out.push(bytes::BLOCK);
            bytes::signed(out, types.index(vec![Type::I32], Vec::new()));
        }
        with(out, bytes::BR_TABLE, self.exits.len() as u32 - 1);
        bytes::number(out, self.label(0));
        (1..self.exits.len()).for_each(|at| bytes::number(out, self.label(at) + around));
        if self.goes_on() {
            out.push(bytes::END);
        }
    }

    // Puts the slots and the number of the exit away, then leaves by that
    // exit with its values.
    fn write_values(&self, first_extra: u32, out: &mut Vec<u8>) {
        let taken = first_extra + self.slots.count();
        for slot in (0..self.slots.count()).rev() {
            with(out, bytes::LOCAL_SET, first_extra + slot);
        }
        with(out, bytes::LOCAL_SET, taken);
        let values = |out: &mut Vec<u8>, at: usize| {
            self.slots.of[at]
                .iter()
                .for_each(|slot| with(out, bytes::LOCAL_GET, first_extra + slot));
        };
        for at in (1..self.exits.len()).rev() {
            with(out, bytes::LOCAL_GET, taken);
            bytes::constant(out, at as u32);
            out.push(bytes::I32_EQ);
            if self.slots.of[at].is_empty() {
                with(out, bytes::BR_IF, self.label(at));
            } else {
                out.extend([bytes::IF, bytes::EMPTY]);
                values(out, at);
                with(out, bytes::BR, self.label(at) + 1);
                out.push(bytes::END);
            }
        }
        values(out, 0);
        self.write_last_jump(out);
    }
}

fn write_local(out: &mut Vec<u8>, op: u8, places: &[Option<u32>], local: u32) {
    if let Some(place) = places[local as usize] {
        with(out, op, place);
    }
}

// The frames to which `code` may jump.
fn jumps(code: &Code) -> &[usize] {
    match code {
        Code::Br(to) | Code::BrIf(to) => std::slice::from_ref(to),
        Code::BrTable(to) => to,
        Code::Return => &[0],
        _ => &[],
    }
}

// The locals that the branch may read, or give back, before it writes them. A
// write holds to the end of the frame in which it stands, as in the rules by
// which wasm itself tells that a local was set.
fn given(function: &Function, live: &Live, branch: &Branch, back: &Locals) -> Locals {
    let none = Locals::none(function.locals.len());
    let (mut given, mut set) = (none.clone(), none);
    let mut outer: Vec<Locals> = Vec::new();
    let leave = |set: &Locals, exit: Exit, given: &mut Locals| {
        let read = live.at(exit);
        back.iter()
            .filter(|&local| read.has(local) && !set.has(local))
            .for_each(|local| given.add(local));
    };
    for op in &function.ops[branch.from..branch.to] {
        match &op.code {
            Code::Open(_) => outer.push(set.clone()),
            Code::Else(_) => set.clone_from(&outer[outer.len() - 1]),
            Code::End(_) => set = outer.pop().unwrap_or(set),
            Code::Get(local) if !set.has(*local) => given.add(*local),
            Code::Set(local) | Code::Tee(local) => set.add(*local),
            code => {
                for frame in jumps(code)
                    .iter()
                    .filter(|&&frame| !function.holds(branch, frame))
                {
                    leave(&set, function.label(*frame), &mut given);
                }
            }
        }
    }
    if branch.falls {
        leave(&set, Exit::End(branch.frame), &mut given);
    }
    given
}
