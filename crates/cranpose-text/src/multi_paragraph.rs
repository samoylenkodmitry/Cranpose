use std::{ops::Range, sync::Arc};

use cranpose_ui_graphics::{Rect, whole};
use smallvec::SmallVec;

use crate::{
    annotated_string::{AnnotatedString, RangeStyle},
    body_lines::BuiltLines,
    font_family_resolver::FontFamilyResolver,
    glyph_ink::PendingInkPast,
    index_range::{narrow, widen},
    layout_body::LayoutBody,
    layout_input::{LayoutInput, ParagraphLengths},
    layout_options::TextLayoutOptions,
    line_text::LineDepth,
    paragraph::TextAlign,
    paragraph_intrinsics::ParagraphIntrinsics,
    placeholder::Placeholder,
    replaced_text::ReplacedText,
    shaped_glyphs::ShapedGlyphs,
    style::{ParagraphStyle, TextStyle},
    synthesized_style::SynthesizedStyle,
    text_layout::{FillReach, LayoutLine, LineRun, TextLayout, WidthRange},
    text_layouter::TextLayouter,
};

/// Lays out a text whose paragraphs have styles of their own, or which holds
/// placeholders: Compose's `MultiParagraph`. Only such a text gives one
/// ([`AnnotatedString::multi_paragraph`]).
#[derive(Clone, Copy, Debug)]
pub struct MultiParagraph {
    // Functions, which the calls that make such a text name: an application
    // that calls none of them links no code of this.
    layout: fn(&MultiParagraphInput<'_>, &mut TextLayouter, &FontFamilyResolver) -> TextLayout,
    intrinsics:
        fn(&MultiParagraphInput<'_>, &mut TextLayouter, &FontFamilyResolver) -> ParagraphIntrinsics,
}

/// Calls its last argument with the input that lays a text out in a style as
/// one paragraph, whatever paragraph styles the text holds.
pub type ParagraphInput<'a> =
    dyn Fn(&AnnotatedString, &TextStyle, &mut dyn FnMut(&LayoutInput<'_>)) + 'a;

/// What a [`MultiParagraph`] lays out.
#[derive(Clone, Copy)]
pub struct MultiParagraphInput<'a> {
    /// The whole text.
    pub text: &'a AnnotatedString,
    /// The style of the whole text, under the styles of its paragraphs.
    pub style: &'a TextStyle,
    /// The widths, the options and the least height that it gives count for
    /// the whole text.
    pub paragraph: &'a ParagraphInput<'a>,
    /// The pixels of a size in sp.
    pub sp: &'a dyn Fn(f32) -> f32,
}

impl MultiParagraphInput<'_> {
    /// Where each placeholder of the text sits in `layout`, which lays this
    /// out, in text order; `None` for one that the line limit or an ellipsis
    /// cuts off. Compose's `placeholderRects`.
    pub fn placeholder_rects(&self, layout: &TextLayout) -> Vec<Option<Rect>> {
        let placeholders = self.text.placeholders();
        let mut rects = Vec::new();
        (self.paragraph)(self.text, self.style, &mut |whole| {
            let replaced = ReplacedText::new(whole, placeholders, self.sp);
            let rect = |placeholder: &RangeStyle<Placeholder>| {
                let mut boxes = replaced.boxes.iter();
                let held =
                    boxes.find(|held| replaced.spans[held.span].range == placeholder.range)?;
                layout.placeholder_rect(placeholder.range.start, held, whole.lengths.grid)
            };
            rects = placeholders.iter().map(rect).collect();
        });
        rects
    }
}

impl MultiParagraph {
    pub(crate) const STACKED: Self = Self {
        layout: stacked_layout,
        intrinsics: widest_intrinsics,
    };

    /// Lays the paragraphs out one below another as one layout, whose
    /// offsets count through the whole text. As Compose does, the paragraphs
    /// share the line limit, and an ellipsis shows where a paragraph passes
    /// what is left of it.
    pub fn layout(
        self,
        input: &MultiParagraphInput<'_>,
        layouter: &mut TextLayouter,
        resolver: &FontFamilyResolver,
    ) -> TextLayout {
        (self.layout)(input, layouter, resolver)
    }

    /// The widest of the paragraphs' intrinsic widths.
    pub fn intrinsics(
        self,
        input: &MultiParagraphInput<'_>,
        layouter: &mut TextLayouter,
        resolver: &FontFamilyResolver,
    ) -> ParagraphIntrinsics {
        (self.intrinsics)(input, layouter, resolver)
    }
}

// One paragraph's text, the style of the whole text with the paragraph's own
// merged over, and where its own aligns its lines.
struct StyledParagraph {
    text: AnnotatedString,
    style: TextStyle,
    align: TextAlign,
}

impl StyledParagraph {
    // The paragraphs of the text of `input` in order.
    fn all_of(input: &MultiParagraphInput<'_>) -> Vec<Self> {
        let (text, style) = (input.text, input.style);
        styled_ranges(text.len(), text.paragraph_styles())
            .into_iter()
            .map(|own| Self {
                text: AnnotatedString::from(Arc::new(text.render_string().subsequence(own.range))),
                style: TextStyle {
                    span_style: style.span_style.clone(),
                    paragraph_style: style.paragraph_style.merge(&own.item),
                },
                align: own.item.text_align,
            })
            .collect()
    }

    // Lays the paragraph out with `lay_out` as `input` asks, with room for its
    // placeholders.
    fn lay_out(&self, input: &MultiParagraphInput<'_>, lay_out: &mut dyn FnMut(&LayoutInput<'_>)) {
        (input.paragraph)(&self.text, &self.style, &mut |own| {
            let placeholders = self.text.placeholders();
            if placeholders.is_empty() {
                lay_out(own);
            } else {
                ReplacedText::new(own, placeholders, input.sp).lay_out(own, lay_out);
            }
        });
    }
}

// The paragraphs of a text of `len` bytes in order with no gap, each with
// those of `styles` around it merged from the outermost in and the default
// style where there is none, as Compose's `normalizedParagraphStyles` splits
// a text. An empty range of a style is an empty paragraph.
fn styled_ranges(
    len: usize,
    styles: &[RangeStyle<ParagraphStyle>],
) -> Vec<RangeStyle<ParagraphStyle>> {
    let mut edges: Vec<usize> = styles
        .iter()
        .flat_map(|style| [style.range.start, style.range.end])
        .chain([0, len])
        .filter(|&edge| edge <= len)
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let paragraph = |range: Range<usize>| RangeStyle {
        item: styles
            .iter()
            .filter(|around| {
                let around = &around.range;
                let holds = around.start <= range.start && range.end <= around.end;
                holds && (range.start < around.end || *around == range)
            })
            .fold(ParagraphStyle::default(), |style, around| {
                style.merge(&around.item)
            }),
        range,
    };
    let mut paragraphs = Vec::with_capacity(edges.len());
    for (index, &edge) in edges.iter().enumerate() {
        if styles.iter().any(|style| style.range == (edge..edge)) {
            paragraphs.push(paragraph(edge..edge));
        }
        if let Some(&end) = edges.get(index + 1) {
            paragraphs.push(paragraph(edge..end));
        }
    }
    if paragraphs.is_empty() {
        paragraphs.push(paragraph(0..0));
    }
    paragraphs
}

fn stacked_layout(
    input: &MultiParagraphInput<'_>,
    layouter: &mut TextLayouter,
    resolver: &FontFamilyResolver,
) -> TextLayout {
    let mut layout = TextLayout::default();
    let paragraphs = StyledParagraph::all_of(input);
    if let [only] = &paragraphs[..]
        && only.align == TextAlign::Unspecified
    {
        only.lay_out(input, &mut |only| {
            layout = layouter.layout(only, resolver);
        });
        return layout;
    }
    (input.paragraph)(input.text, input.style, &mut |whole| {
        let options = whole.options.normalized();
        // What counts for the whole text. Its paragraphs rounded their widths.
        let whole = LayoutInput {
            lengths: ParagraphLengths {
                grid: whole.lengths.grid,
                min_height: whole.lengths.min_height,
                ..ParagraphLengths::default()
            },
            options,
            ..whole.clone()
        };
        layout.refill((whole.min_width, whole.max_width), |body| {
            body.set_follows_max(options.soft_wrap || options.overflow.is_ellipsis());
            let mut stack = Stack::new(whole.lengths.grid);
            let last = paragraphs.len() - 1;
            for (index, paragraph) in paragraphs.iter().enumerate() {
                let mut part = TextLayout::default();
                paragraph.lay_out(input, &mut |own| {
                    let own = LayoutInput {
                        options: TextLayoutOptions {
                            min_lines: 1,
                            max_lines: options.max_lines - stack.built.lines.len(),
                            ..options
                        },
                        lengths: ParagraphLengths {
                            min_height: 0.0,
                            ..own.lengths
                        },
                        ..own.clone()
                    };
                    part = layouter.layout(&own, resolver);
                });
                stack.add(&part, paragraph, body);
                let full = stack.built.lines.len() >= options.max_lines && index < last;
                if part.did_overflow_height() || full {
                    body.set_did_overflow_height(true);
                    break;
                }
            }
            let reach = FillReach {
                ink: body.ink_reach(),
                synthesized: stack.synthesized,
                past: PendingInkPast::Scan,
            };
            (stack.finish(&whole, layouter, body), reach)
        });
    });
    layout
}

fn widest_intrinsics(
    input: &MultiParagraphInput<'_>,
    layouter: &mut TextLayouter,
    resolver: &FontFamilyResolver,
) -> ParagraphIntrinsics {
    let mut widest = ParagraphIntrinsics {
        min_intrinsic_width: 0.0,
        max_intrinsic_width: 0.0,
    };
    for paragraph in StyledParagraph::all_of(input) {
        paragraph.lay_out(input, &mut |own| {
            let own = layouter.intrinsics(own, resolver);
            widest = ParagraphIntrinsics {
                min_intrinsic_width: widest.min_intrinsic_width.max(own.min_intrinsic_width),
                max_intrinsic_width: widest.max_intrinsic_width.max(own.max_intrinsic_width),
            };
        });
    }
    widest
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
    fn add(&mut self, part: &TextLayout, paragraph: &StyledParagraph, body: &mut LayoutBody) {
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
        self.text += paragraph.text.len();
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
