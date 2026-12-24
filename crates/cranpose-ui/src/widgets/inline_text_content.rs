//! Content that is not text inside a line of text.

use std::rc::Rc;

use cranpose_core::{NodeId, collections::map::HashMap};
use cranpose_ui_layout::{
    Constraints, Measurables, MeasurePolicy, MeasureResult, MeasureScope, Placement, round_to_px,
};

use crate::{
    composable,
    modifier::Modifier,
    text::{
        AnnotatedString, Placeholder, RangeStyle, SharedTextStyle, TextLayoutOptions, TextStyle,
        measure::placeholder_rects,
    },
    text_modifier_node::shared_text_style,
    widgets::{BasicTextWithOptions, Box, BoxSpec, Layout},
};

/// What a text shows in the room `placeholder` leaves in its line: Compose's
/// `InlineTextContent`.
#[derive(Clone)]
pub struct InlineTextContent {
    placeholder: Placeholder,
    children: Rc<dyn Fn(&str)>,
}

impl InlineTextContent {
    /// Content that `children` composes from the alternate text it stands
    /// for, in the room of `placeholder`.
    pub fn new(placeholder: Placeholder, children: impl Fn(&str) + 'static) -> Self {
        Self {
            placeholder,
            children: Rc::new(children),
        }
    }
}

impl PartialEq for InlineTextContent {
    fn eq(&self, other: &Self) -> bool {
        self.placeholder == other.placeholder && Rc::ptr_eq(&self.children, &other.children)
    }
}

/// Displays `text` in `style` with the given layout `options` and the
/// content of `inline_content` in the places
/// [`Builder::append_inline_content`] left for each id. A place whose id has
/// no content shows its alternate text. Compose's `BasicText` with
/// `inlineContent`.
///
/// [`Builder::append_inline_content`]: cranpose_text::annotated_string::Builder::append_inline_content
///
/// # Example
///
/// ```rust
/// use cranpose_ui::{
///     text::{AnnotatedString, Placeholder, PlaceholderVerticalAlign, TextUnit},
///     *,
/// };
///
/// #[composable]
/// fn Rating() {
///     let star = InlineTextContent::new(
///         Placeholder {
///             width: TextUnit::Em(1.0),
///             height: TextUnit::Em(1.0),
///             placeholder_vertical_align: PlaceholderVerticalAlign::TextCenter,
///         },
///         |_alternate_text| {
///             Spacer(Modifier::empty().fill_max_size().background(Color::RED));
///         },
///     );
///     BasicTextWithInlineContent(
///         AnnotatedString::builder()
///             .append("Rated 5 ")
///             .append_inline_content("star", "stars")
///             .to_annotated_string(),
///         Modifier::empty(),
///         TextStyle::default(),
///         TextLayoutOptions::default(),
///         [("star".to_owned(), star)].into_iter().collect(),
///     );
/// }
/// ```
#[composable]
pub fn BasicTextWithInlineContent(
    text: AnnotatedString,
    modifier: Modifier,
    style: TextStyle,
    options: TextLayoutOptions,
    inline_content: HashMap<String, InlineTextContent>,
) -> NodeId {
    let mut placed: Vec<(String, InlineTextContent)> = Vec::new();
    let given = text.placeholders().to_vec();
    let text = text.with_placeholders(|id, alternate_text| {
        let content = inline_content.get(id)?;
        placed.push((alternate_text.to_owned(), content.clone()));
        Some(content.placeholder)
    });
    let policy = InlineContentPolicy {
        text: text.clone(),
        given,
        style: shared_text_style(&style),
        options,
    };
    Layout(modifier, policy, move || {
        BasicTextWithOptions(text.clone(), Modifier::empty(), style.clone(), options);
        for (alternate_text, content) in &placed {
            let (alternate_text, content) = (alternate_text.clone(), content.clone());
            Box(Modifier::empty(), BoxSpec::default(), move || {
                (content.children)(&alternate_text);
            });
        }
    })
}

// Measures the text, the first child, and puts the others in the room its
// placeholders leave, in text order.
#[derive(Clone, PartialEq)]
struct InlineContentPolicy {
    text: AnnotatedString,
    // The placeholders the text came with, whose content the widget has not.
    given: Vec<RangeStyle<Placeholder>>,
    style: SharedTextStyle,
    options: TextLayoutOptions,
}

impl MeasurePolicy for InlineContentPolicy {
    fn measure(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let mut children = measurables.iter();
        let Some(text) = children.next() else {
            let (width, height) = constraints.constrain(0.0, 0.0);
            return MeasureResult::new(cranpose_ui_graphics::Size::new(width, height), Vec::new());
        };
        let text = text.measure(constraints);
        let size = cranpose_ui_graphics::Size::new(text.width(), text.height());
        let mut placements = vec![Placement::new(text.node_id(), 0.0, 0.0, 0.0)];
        let rects = placeholder_rects(&self.text, &self.style, self.options, size);
        let density = scope.density();
        let own = self.text.placeholders().iter().zip(rects);
        let own = own.filter(|(held, _)| !self.given.contains(held));
        for (child, (_, rect)) in children.zip(own) {
            // Content the line limit or an ellipsis cuts off takes no place.
            let Some(rect) = rect else { continue };
            let placeable = child.measure(Constraints::tight(rect.width, rect.height));
            placements.push(Placement::new(
                placeable.node_id(),
                round_to_px(rect.x, density),
                round_to_px(rect.y, density),
                0.0,
            ));
        }
        MeasureResult::new(size, placements).with_alignment_lines(text.alignment_lines())
    }

    fn min_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        let text = measurables.iter().next();
        text.map_or(0.0, |text| text.min_intrinsic_width(height))
    }

    fn max_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        let text = measurables.iter().next();
        text.map_or(0.0, |text| text.max_intrinsic_width(height))
    }

    fn min_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        let text = measurables.iter().next();
        text.map_or(0.0, |text| text.min_intrinsic_height(width))
    }

    fn max_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        let text = measurables.iter().next();
        text.map_or(0.0, |text| text.max_intrinsic_height(width))
    }
}
