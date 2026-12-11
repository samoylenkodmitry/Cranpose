use crate::{render::TargetRect, scissor::target_rects_overlap};

// Most reaches kept; past this the records count as reaching anywhere, so a
// draw checks a bounded list.
const MAX_REACHES: usize = 64;

// The target pixels the records the open arena chunk took since its paint
// was last drawn can colour. A draw that misses them may go ahead of that
// paint: the shadow under each card of a list then leaves the cards before
// it to paint in one draw.
#[derive(Default)]
pub(super) struct Unpainted {
    reaches: Vec<TargetRect>,
    anywhere: bool,
}

impl Unpainted {
    // Adds records that colour pixels of `reach` only, or any pixel without one.
    pub(super) fn mark(&mut self, reach: Option<TargetRect>) {
        match reach {
            Some(reach) if self.reaches.len() < MAX_REACHES => self.reaches.push(reach),
            _ => self.anywhere = true,
        }
    }

    // Whether a draw touching `rect` shares no pixel with the records.
    pub(super) fn misses(&self, rect: TargetRect) -> bool {
        !self.anywhere
            && !self
                .reaches
                .iter()
                .any(|reach| target_rects_overlap(*reach, rect))
    }

    // Forgets the records, whose paint is drawn.
    pub(super) fn clear(&mut self) {
        self.reaches.clear();
        self.anywhere = false;
    }
}
