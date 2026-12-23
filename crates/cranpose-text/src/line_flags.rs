// Whether a line shows an ellipsis and whether its paragraph goes on in the
// next line, in one byte that a line on its own keeps as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LineFlags(u8);

const ELLIPSIZED: u8 = 1 << 0;
const PARAGRAPH_GOES_ON: u8 = 1 << 1;

impl LineFlags {
    // The flags of a line that shows an ellipsis.
    pub(crate) const ELLIPSIZED: Self = Self(ELLIPSIZED);

    pub(crate) fn is_ellipsized(self) -> bool {
        self.0 & ELLIPSIZED != 0
    }

    // Whether justified text stretches the line.
    pub(crate) fn stretches(self) -> bool {
        self.0 & (ELLIPSIZED | PARAGRAPH_GOES_ON) == PARAGRAPH_GOES_ON
    }

    pub(crate) fn note_paragraph_goes_on(&mut self) {
        self.0 |= PARAGRAPH_GOES_ON;
    }
}
