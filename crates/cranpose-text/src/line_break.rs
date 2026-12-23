use std::fmt;

/// How a paragraph is broken into lines: how hard layout works to even them
/// out, which breaks it allows, and whether it keeps phrases whole. Compose's
/// `LineBreak`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LineBreak(u8);

// A style compares and hashes the one byte at once: the strategy in the two
// lowest bits, the strictness in the three above and the word break on top.
const STRICTNESS_SHIFT: u8 = 2;
const WORD_BREAK_SHIFT: u8 = 5;

/// How the words of a paragraph spread over its lines. Compose's `LineBreak.Strategy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum LineBreakStrategy {
    /// No strategy is set. Acts like `Simple`.
    #[default]
    Unspecified,
    /// Fills each line with as many words as fit. Fast, and the wrap changes little while
    /// the user edits text.
    Simple,
    /// Spreads the words over the lines to even out their lengths, leaving the last line
    /// free to stay short. Costs more than `Simple`.
    HighQuality,
    /// Spreads the words over all lines, the last one included. Costs more than `Simple`.
    Balanced,
}

/// How strictly a line keeps marks from its start and its end. Compose's
/// `LineBreak.Strictness`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum LineBreakStrictness {
    /// No strictness is set. Acts like `Default`.
    #[default]
    Unspecified,
    /// The usual rules of the text's language.
    Default,
    /// The fewest rules, for short lines such as those of a newspaper.
    Loose,
    /// The rules most text follows.
    Normal,
    /// The most rules: no line starts with a small kana, for one.
    Strict,
}

/// How lines break in text that puts no space between its words. Compose's
/// `LineBreak.WordBreak`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum WordBreak {
    /// Nothing is set. Acts like `Default`.
    #[default]
    Unspecified,
    /// Between any two characters the rules of the text's language allow.
    Default,
    /// Between phrases: a Korean line ends between words, and a Japanese one between
    /// phrases, which the `japanese-phrase-line-breaks` feature finds.
    Phrase,
}

impl LineBreak {
    /// Nothing is set. The value comes from an enclosing style and acts like `SIMPLE` when no
    /// style sets it.
    pub const UNSPECIFIED: Self = Self::new(
        LineBreakStrategy::Unspecified,
        LineBreakStrictness::Unspecified,
        WordBreak::Unspecified,
    );
    /// Fast breaking for text the user edits. Compose's `LineBreak.Simple`.
    pub const SIMPLE: Self = Self::new(
        LineBreakStrategy::Simple,
        LineBreakStrictness::Normal,
        WordBreak::Default,
    );
    /// Even lines that keep the strictest rules, for longer text to read. Compose's
    /// `LineBreak.Paragraph`.
    pub const PARAGRAPH: Self = Self::new(
        LineBreakStrategy::HighQuality,
        LineBreakStrictness::Strict,
        WordBreak::Default,
    );
    /// Lines of like lengths that keep phrases whole, for short text such as titles.
    /// Compose's `LineBreak.Heading`.
    pub const HEADING: Self = Self::new(
        LineBreakStrategy::Balanced,
        LineBreakStrictness::Loose,
        WordBreak::Phrase,
    );

    /// Breaks lines by `strategy`, `strictness` and `word_break`.
    pub const fn new(
        strategy: LineBreakStrategy,
        strictness: LineBreakStrictness,
        word_break: WordBreak,
    ) -> Self {
        let strategy = match strategy {
            LineBreakStrategy::Unspecified => 0,
            LineBreakStrategy::Simple => 1,
            LineBreakStrategy::HighQuality => 2,
            LineBreakStrategy::Balanced => 3,
        };
        let strictness = match strictness {
            LineBreakStrictness::Unspecified => 0,
            LineBreakStrictness::Default => 1,
            LineBreakStrictness::Loose => 2,
            LineBreakStrictness::Normal => 3,
            LineBreakStrictness::Strict => 4,
        };
        let word_break = match word_break {
            WordBreak::Unspecified => 0,
            WordBreak::Default => 1,
            WordBreak::Phrase => 2,
        };
        Self(strategy | strictness << STRICTNESS_SHIFT | word_break << WORD_BREAK_SHIFT)
    }

    /// How the words spread over the lines.
    pub const fn strategy(self) -> LineBreakStrategy {
        match self.0 & 0b11 {
            0 => LineBreakStrategy::Unspecified,
            1 => LineBreakStrategy::Simple,
            2 => LineBreakStrategy::HighQuality,
            _ => LineBreakStrategy::Balanced,
        }
    }

    /// How strictly the rules for small kana, hyphens and other marks that may not start or
    /// end a line apply.
    pub const fn strictness(self) -> LineBreakStrictness {
        match self.0 >> STRICTNESS_SHIFT & 0b111 {
            0 => LineBreakStrictness::Unspecified,
            1 => LineBreakStrictness::Default,
            2 => LineBreakStrictness::Loose,
            3 => LineBreakStrictness::Normal,
            _ => LineBreakStrictness::Strict,
        }
    }

    /// How lines break inside text that puts no space between its words.
    pub const fn word_break(self) -> WordBreak {
        match self.0 >> WORD_BREAK_SHIFT {
            0 => WordBreak::Unspecified,
            1 => WordBreak::Default,
            _ => WordBreak::Phrase,
        }
    }

    /// Whether the value is not `UNSPECIFIED`.
    pub fn is_specified(self) -> bool {
        self != Self::UNSPECIFIED
    }

    /// Returns `self` when it is specified, otherwise the value returned by `fallback`.
    pub fn take_or_else(self, fallback: impl FnOnce() -> Self) -> Self {
        if self.is_specified() {
            self
        } else {
            fallback()
        }
    }

    // Whether the words spread to even out the lines, rather than fill each.
    pub(crate) fn evens_lines(self) -> bool {
        matches!(
            self.strategy(),
            LineBreakStrategy::HighQuality | LineBreakStrategy::Balanced
        )
    }
}

impl fmt::Debug for LineBreak {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LineBreak")
            .field("strategy", &self.strategy())
            .field("strictness", &self.strictness())
            .field("word_break", &self.word_break())
            .finish()
    }
}
