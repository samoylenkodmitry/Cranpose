use cranpose_ui_graphics::whole;
use smallvec::SmallVec;

use crate::{
    body_lines::BuiltLines,
    font_family_resolver::FontFamilyResolver,
    index_range::{narrow, widen},
    layout_body::LayoutBody,
    layout_input::{LayoutInput, ParagraphLengths},
    layout_options::TextLayoutOptions,
    line_text::LineDepth,
    paragraph::TextAlign,
    paragraph_intrinsics::ParagraphIntrinsics,
    shaped_glyphs::ShapedGlyphs,
    style::ParagraphStyle,
    synthesized_style::SynthesizedStyle,
    text_layout::{LayoutLine, LineRun, TextLayout, WidthRange},
    text_layouter::TextLayouter,
};

/// One paragraph of a text whose paragraphs have styles of their own.
#[derive(Clone, Debug)]
pub struct StackedParagraph<'a> {
    /// The paragraph: its own text, the spans of that and its style.
    pub input: LayoutInput<'a>,
    /// Where its own style aligns its lines, `Unspecified` where the style
    /// of the whole text does.
    pub align: TextAlign,
}

/// The paragraphs of one text, each laid out below the last: Compose's
/// `MultiParagraph`. The paragraphs follow each other in the text with no
/// gap, and the widths, the options and the least height of the first count
/// for all.
#[derive(Clone, Copy, Debug)]
pub struct ParagraphStack<'a> {
    /// The paragraphs in text order.
    pub paragraphs: &'a [StackedParagraph<'a>],
    /// Where the style of the whole text aligns the lines.
    pub align: TextAlign,
}

impl ParagraphStack<'_> {
    /// Lays the paragraphs out as one layout, whose offsets count through
    /// the whole text. As Compose does, the paragraphs share the line limit,
    /// and an ellipsis shows where a paragraph passes what is left of it.
    pub fn layout(&self, layouter: &mut TextLayouter, resolver: &FontFamilyResolver) -> TextLayout {
        let mut layout = TextLayout::default();
        let Some(first) = self.paragraphs.first() else {
            return layout;
        };
        if self.paragraphs.len() == 1 && first.align == TextAlign::Unspecified {
            return layouter.layout(&first.input, resolver);
        }
        let options = first.input.options.normalized();
        // What counts for the whole text. Its paragraphs rounded their widths.
        let whole = LayoutInput {
            paragraph: &ParagraphStyle {
                text_align: self.align,
                ..ParagraphStyle::default()
            },
            lengths: ParagraphLengths {
                grid: first.input.lengths.grid,
                min_height: first.input.lengths.min_height,
                ..ParagraphLengths::default()
            },
            options,
            ..first.input.clone()
        };
        layout.refill((whole.min_width, whole.max_width), |body| {
            body.set_follows_max(options.soft_wrap || options.overflow.is_ellipsis());
            let mut stack = Stack::new(whole.lengths.grid);
            let last = self.paragraphs.len() - 1;
            for (index, paragraph) in self.paragraphs.iter().enumerate() {
                let input = LayoutInput {
                    options: TextLayoutOptions {
                        min_lines: 1,
                        max_lines: options.max_lines - stack.built.lines.len(),
                        ..options
                    },
                    lengths: ParagraphLengths {
                        min_height: 0.0,
                        ..paragraph.input.lengths
                    },
                    ..paragraph.input.clone()
                };
                let part = layouter.layout(&input, resolver);
                stack.add(&part, paragraph, body);
                let full = stack.built.lines.len() >= options.max_lines && index < last;
                if part.did_overflow_height() || full {
                    body.set_did_overflow_height(true);
                    break;
                }
            }
            let reach = (body.ink_reach(), stack.synthesized);
            (stack.finish(&whole, layouter, body), reach)
        });
        layout
    }

    /// The widest of the paragraphs' intrinsic widths.
    pub fn intrinsics(
        &self,
        layouter: &mut TextLayouter,
        resolver: &FontFamilyResolver,
    ) -> ParagraphIntrinsics {
        let none = ParagraphIntrinsics {
            min_intrinsic_width: 0.0,
            max_intrinsic_width: 0.0,
        };
        self.paragraphs.iter().fold(none, |widest, paragraph| {
            let own = layouter.intrinsics(&paragraph.input, resolver);
            ParagraphIntrinsics {
                min_intrinsic_width: widest.min_intrinsic_width.max(own.min_intrinsic_width),
                max_intrinsic_width: widest.max_intrinsic_width.max(own.max_intrinsic_width),
            }
        })
    }
}

// The paragraphs laid out so far: their lines, runs and glyphs, how much of
// the text they hold and how far down they reach.
struct Stack {
    built: BuiltLines,
    glyphs: ShapedGlyphs,
    text: usize,
    bottom: LineDepth,
    grid: f32,
    // Where each line aligns in its own paragraph.
    aligns: Vec<TextAlign>,
    // The widths at which every paragraph keeps its lines.
    hold: Option<WidthRange>,
    synthesized: SynthesizedStyle,
}

impl Stack {
    fn new(grid: f32) -> Self {
        Self {
            built: BuiltLines::default(),
            glyphs: ShapedGlyphs::default(),
            text: 0,
            bottom: LineDepth::default(),
            grid,
            aligns: Vec::new(),
            hold: Some(WidthRange::ALL),
            synthesized: SynthesizedStyle::default(),
        }
    }

    // Adds the lines of `paragraph`, laid out as `part`, below the others.
    // A paragraph with a natural width under the whole text's holds its
    // lines at that too, as it breaks none of them.
    fn add(&mut self, part: &TextLayout, paragraph: &StackedParagraph<'_>, body: &mut LayoutBody) {
        let own = part.body();
        let (text, glyphs, top) = (self.text, self.glyphs.len(), self.bottom.pixels);
        let below = |y: f32| (top + whole::round(y * self.grid)) / self.grid;
        let faces: SmallVec<[u32; 4]> = own
            .faces()
            .iter()
            .map(|face| narrow(body.face_index(face)))
            .collect();
        if self.built.lines.is_empty() {
            body.advance = own.advance;
        }
        for index in 0..own.lines.len() {
            let line = own.line(index);
            let first_run = self.built.runs.len();
            let runs = own.line_runs(index);
            self.built.runs.extend(runs.iter().map(|run| LineRun {
                text: run.text.after(text),
                glyphs: run.glyphs.after(glyphs),
                face: faces[widen(run.face)],
                ..*run
            }));
            body.or_rtl(line.level.is_rtl());
            self.built.lines.push(LayoutLine {
                text: line.text.after(text),
                visible_end: line.visible_end.saturating_add(narrow(text)),
                runs: (first_run..self.built.runs.len()).into(),
                top: below(line.top),
                baseline: below(line.baseline),
                bottom: below(line.bottom),
                ..line
            });
            self.aligns.push(paragraph.align);
        }
        let all = 0..own.glyphs.len();
        let at = narrow(text);
        self.glyphs.extend(
            own.glyphs
                .run(all.clone())
                .iter()
                .map(|glyph| glyph.in_cluster(glyph.cluster.saturating_add(at))),
            own.glyphs.offsets(all).unwrap_or_default(),
        );
        body.widest = body.widest.max(own.widest);
        body.content_width = body.content_width.max(own.content_width);
        body.set_ink_reach(body.ink_reach().max(own.ink_reach()));
        self.hold = self.hold.zip(own.hold()).map(|(mut hold, own)| {
            hold.narrow(own.min, own.max);
            hold
        });
        self.synthesized = self.synthesized.join(part.synthesized_style());
        self.text += paragraph.input.text.len();
        self.bottom = LineDepth::at(top + whole::round(own.height * self.grid), self.grid);
    }

    // Moves the lines into `body` and aligns them across the width that the
    // paragraphs of `whole` take; the width the lines wrap at.
    fn finish(
        self,
        whole: &LayoutInput<'_>,
        layouter: &mut TextLayouter,
        body: &mut LayoutBody,
    ) -> f32 {
        let lines = (self.built, self.glyphs);
        layouter.finish_paragraphs(lines, self.hold, (whole, self.bottom.layout), body);
        if self.aligns.iter().any(|own| *own != TextAlign::Unspecified) {
            let width = body.width_between(whole.min_width, whole.max_width);
            body.align_lines_apart(&self.aligns, width, whole.paragraph.text_align);
        }
        body.wrap_width(whole.min_width, whole.max_width)
    }
}
