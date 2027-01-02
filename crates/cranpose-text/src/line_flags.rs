use crate::paragraph::TextAlign;

// Whether a line shows an ellipsis, whether its paragraph goes on in the next
// line and how its own paragraph aligns it, in one byte that a line on its own
// keeps as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LineFlags(u8);

const ELLIPSIZED: u8 = 1 << 0;
const PARAGRAPH_GOES_ON: u8 = 1 << 1;
const ALIGN_SHIFT: u8 = 2;

// The alignments by the number that the flags hold for each.
const ALIGNS: [TextAlign; 7] = [
    TextAlign::Unspecified,
    TextAlign::Left,
    TextAlign::Right,
    TextAlign::Center,
    TextAlign::Justify,
    TextAlign::Start,
    TextAlign::End,
];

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

    // Whether the next line is known to go on with the line's paragraph.
    pub(crate) fn paragraph_goes_on(self) -> bool {
        self.0 & PARAGRAPH_GOES_ON != 0
    }

    pub(crate) fn note_paragraph_goes_on(&mut self) {
        self.0 |= PARAGRAPH_GOES_ON;
    }

    // Where the line aligns in a text whose style says `text`: where the
    // style of its own paragraph says, if it does.
    pub(crate) fn align_in(self, text: TextAlign) -> TextAlign {
        match ALIGNS.get(usize::from(self.0 >> ALIGN_SHIFT)) {
            None | Some(TextAlign::Unspecified) => text,
            Some(&own) => own,
        }
    }

    pub(crate) fn to_raw(self) -> u8 {
        self.0
    }

    pub(crate) fn from_raw(raw: u8) -> Self {
        Self(raw)
    }

    pub(crate) fn set_align(&mut self, align: TextAlign) {
        let shown = self.0 & (ELLIPSIZED | PARAGRAPH_GOES_ON);
        let number = ALIGNS.iter().position(|&own| own == align);
        let number = number.and_then(|number| u8::try_from(number).ok());
        self.0 = shown | number.unwrap_or_default() << ALIGN_SHIFT;
    }
}
