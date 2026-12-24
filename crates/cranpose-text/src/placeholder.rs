use crate::unit::TextUnit;

/// The room left in a line of text for content that is not text: Compose's
/// `Placeholder`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placeholder {
    /// How much of the line it takes, in `Sp` or as a multiple of the font
    /// size around it.
    pub width: TextUnit,
    /// How tall it is, in `Sp` or as a multiple of the font size around it.
    pub height: TextUnit,
    /// Where it sits in the height of its line.
    pub placeholder_vertical_align: PlaceholderVerticalAlign,
}

/// Where a [`Placeholder`] sits in the height of its line. A line grows
/// where the placeholder does not fit it. Compose's
/// `PlaceholderVerticalAlign`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaceholderVerticalAlign {
    /// Its bottom is on the baseline.
    AboveBaseline,
    /// Its top is at the top of the line.
    Top,
    /// Its bottom is at the bottom of the line.
    Bottom,
    /// Its middle is in the middle of the line.
    Center,
    /// Its top is at the top of the text before it.
    TextTop,
    /// Its bottom is at the bottom of the text before it.
    TextBottom,
    /// Its middle is in the middle of the text before it.
    TextCenter,
}
