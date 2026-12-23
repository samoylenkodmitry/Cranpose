use super::WearScalingItemInfo;

/// Writes the rows that a measure places over those of the last measure.
pub(super) struct PlacedRows<'a> {
    rows: &'a mut Vec<WearScalingItemInfo>,
    placed: usize,
    changed: bool,
}

impl<'a> PlacedRows<'a> {
    pub(super) fn over(rows: &'a mut Vec<WearScalingItemInfo>) -> Self {
        Self {
            rows,
            placed: 0,
            changed: false,
        }
    }

    pub(super) fn push(&mut self, row: WearScalingItemInfo) {
        match self.rows.get_mut(self.placed) {
            Some(before) => {
                self.changed |= *before != row;
                *before = row;
            }
            None => {
                self.changed = true;
                self.rows.push(row);
            }
        }
        self.placed += 1;
    }

    /// How many rows the measure placed, and whether they differ from those
    /// of the last measure.
    pub(super) fn finish(self) -> (usize, bool) {
        let changed = self.changed || self.placed < self.rows.len();
        self.rows.truncate(self.placed);
        (self.placed, changed)
    }
}
