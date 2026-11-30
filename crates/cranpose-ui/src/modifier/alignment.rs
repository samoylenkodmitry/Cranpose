use super::{
    Alignment, HorizontalAlignment, Modifier, VerticalAlignment, inspector_metadata, packed::Plain,
};
use crate::modifier_nodes::AlignmentElement;

impl Modifier {
    /// Aligns this child's first text baseline with siblings that also request
    /// baseline alignment in a Row. A child without a baseline is placed at the top.
    pub fn align_by_baseline(self) -> Self {
        self.push_plain_inspected(&Plain::Alignment(AlignmentElement::row_baseline()), || {
            inspector_metadata("alignByBaseline", |_| {})
        })
    }

    /// Aligns this child inside a `Box` by `alignment`. Compose's `BoxScope.align`.
    pub fn align(self, alignment: Alignment) -> Self {
        self.push_plain_inspected(
            &Plain::Alignment(AlignmentElement::box_alignment(alignment)),
            move || {
                inspector_metadata("align", move |info| {
                    info.add_alignment("boxAlignment", alignment);
                })
            },
        )
    }

    /// Aligns this child inside a `Box`. Same as [`Self::align`].
    #[expect(non_snake_case, reason = "names follow Compose's casing")]
    pub fn alignInBox(self, alignment: Alignment) -> Self {
        self.align(alignment)
    }

    /// Aligns this child horizontally inside a `Column`. Compose's `ColumnScope.align`.
    #[expect(non_snake_case, reason = "names follow Compose's casing")]
    pub fn alignInColumn(self, alignment: HorizontalAlignment) -> Self {
        self.push_plain_inspected(
            &Plain::Alignment(AlignmentElement::column_alignment(alignment)),
            move || {
                inspector_metadata("alignInColumn", move |info| {
                    info.add_alignment("columnAlignment", alignment);
                })
            },
        )
    }

    /// Aligns this child vertically inside a `Row`. Compose's `RowScope.align`.
    #[expect(non_snake_case, reason = "names follow Compose's casing")]
    pub fn alignInRow(self, alignment: VerticalAlignment) -> Self {
        self.push_plain_inspected(
            &Plain::Alignment(AlignmentElement::row_alignment(alignment)),
            move || {
                inspector_metadata("alignInRow", move |info| {
                    info.add_alignment("rowAlignment", alignment);
                })
            },
        )
    }
}
