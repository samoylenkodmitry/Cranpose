//! Which locals the code after each frame, and each loop from its start on,
//! still reads.

use crate::function::{Code, Exit, FrameKind, Function};

#[derive(Clone, PartialEq, Eq, Default)]
pub(crate) struct Locals(Vec<u64>);

impl Locals {
    pub(crate) fn none(count: usize) -> Self {
        Self(vec![0; count.div_ceil(64)])
    }

    pub(crate) fn has(&self, local: u32) -> bool {
        self.0[local as usize / 64] >> (local % 64) & 1 == 1
    }

    pub(crate) fn add(&mut self, local: u32) {
        self.0[local as usize / 64] |= 1 << (local % 64);
    }

    fn drop(&mut self, local: u32) {
        self.0[local as usize / 64] &= !(1 << (local % 64));
    }

    // Adds the locals of `other`; whether that added any.
    pub(crate) fn join(&mut self, other: &Self) -> bool {
        let mut grew = false;
        for (mine, more) in self.0.iter_mut().zip(&other.0) {
            grew |= *more & !*mine != 0;
            *mine |= more;
        }
        grew
    }

    pub(crate) fn keep(&mut self, other: &Self) {
        for (mine, more) in self.0.iter_mut().zip(&other.0) {
            *mine &= more;
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        (0..self.0.len() as u32 * 64).filter(|&local| self.has(local))
    }
}

// The locals read later, by frame.
pub(crate) struct Live {
    // From the end of the frame on.
    after: Vec<Locals>,
    // From the start of the frame, a loop, on.
    again: Vec<Locals>,
}

impl Live {
    pub(crate) fn of(function: &Function) -> Self {
        let none = Locals::none(function.locals.len());
        let mut live = Self {
            after: vec![none.clone(); function.frames.len()],
            again: vec![none.clone(); function.frames.len()],
        };
        while live.pass(function, &none) {}
        live
    }

    pub(crate) fn at(&self, exit: Exit) -> &Locals {
        match exit {
            Exit::End(frame) => &self.after[frame],
            Exit::Start(frame) => &self.again[frame],
        }
    }

    // One walk from the end to the start; whether a loop's start grew, which
    // the branches back to it saw too late.
    fn pass(&mut self, function: &Function, none: &Locals) -> bool {
        let mut now = none.clone();
        let mut grew = false;
        let mut otherwise = vec![None; function.frames.len()];
        for op in function.ops.iter().rev() {
            match &op.code {
                Code::End(frame) => self.after[*frame] = now.clone(),
                Code::Else(frame) => {
                    otherwise[*frame] =
                        Some(std::mem::replace(&mut now, self.after[*frame].clone()));
                }
                Code::Open(frame) => match function.frames[*frame].kind {
                    FrameKind::Loop => grew |= self.again[*frame].join(&now),
                    FrameKind::If => {
                        now.join(otherwise[*frame].as_ref().unwrap_or(&self.after[*frame]));
                    }
                    _ => {}
                },
                Code::Br(to) => now = self.at(function.label(*to)).clone(),
                Code::BrIf(to) => {
                    now.join(self.at(function.label(*to)));
                }
                Code::BrTable(to) => {
                    now = none.clone();
                    for &frame in to {
                        now.join(self.at(function.label(frame)));
                    }
                }
                Code::Return | Code::Trap => now = none.clone(),
                Code::Get(local) => now.add(*local),
                Code::Set(local) | Code::Tee(local) => now.drop(*local),
                Code::Plain => {}
            }
        }
        grew
    }
}
