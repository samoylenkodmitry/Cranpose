use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use cranpose_foundation::{ModifierNodeElement, NodeCapabilities, WeakNodeHandle};

use super::TextModifierNode;
use crate::{
    density::Density,
    text::{
        AnnotatedString, FontWeight, TextLayoutOptions, TextStyle, TextUnit,
        recent_values::RecentValues,
    },
};

/// Element that creates and updates TextModifierNode instances.
///
/// This follows the modifier element pattern where the element is responsible for:
/// - Creating new nodes (via `create`)
/// - Updating existing nodes when properties change (via `update`)
/// - Declaring capabilities (LAYOUT | DRAW | SEMANTICS)
///
/// Matches Jetpack Compose: `TextStringSimpleElement` in BasicText.kt
#[derive(Debug, Clone)]
pub struct TextModifierElement {
    text: AnnotatedString,
    style: Arc<TextStyle>,
    options: TextLayoutOptions,
    density: Density,
}

impl TextModifierElement {
    /// A text laid out on `density`'s device pixel grid, the composition's
    /// [`crate::density::density`] where a `Text` is composed.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Compose's Text takes its style by value; the function shares it without a copy"
    )]
    pub fn new(
        text: AnnotatedString,
        style: TextStyle,
        options: TextLayoutOptions,
        density: Density,
    ) -> Self {
        Self::with_shared_style(text, shared_text_style(&style), options, density)
    }

    // `Self::new` for a style `shared_text_style` already shared.
    pub(crate) fn with_shared_style(
        text: AnnotatedString,
        style: Arc<TextStyle>,
        options: TextLayoutOptions,
        density: Density,
    ) -> Self {
        Self {
            text,
            style,
            options: options.normalized(),
            density,
        }
    }

    // Whether the element shows `text` in `style` with `options` on `density`.
    fn shows(
        &self,
        text: &AnnotatedString,
        style: &Arc<TextStyle>,
        options: TextLayoutOptions,
        density: Density,
    ) -> bool {
        self.text == *text
            && (Arc::ptr_eq(&self.style, style) || self.style == *style)
            && self.options == options
            && self.density == density
    }
}

impl PartialEq for TextModifierElement {
    fn eq(&self, other: &Self) -> bool {
        self.shows(&other.text, &other.style, other.options, other.density)
    }
}

// How many recent text styles `shared_text_style` keeps.
const SHARED_TEXT_STYLES: usize = 16;

// A text style recently composed, which [`shared_text_style`] shares, and
// its render hash, which each text node of the style keys its layouts by.
pub(crate) struct SharedTextStyle {
    font_size: TextUnit,
    color: Option<cranpose_ui_graphics::Color>,
    font_weight: Option<FontWeight>,
    style: Arc<TextStyle>,
    render_hash: u64,
}

impl SharedTextStyle {
    #[inline]
    fn matches(&self, style: &TextStyle) -> bool {
        self.font_size == style.span_style.font_size
            && self.color == style.span_style.color
            && self.font_weight == style.span_style.font_weight
            && *self.style == *style
    }
}

// The text styles recently composed, which [`shared_text_style`] shares.
pub(crate) type RecentTextStyles = RecentValues<SharedTextStyle, SHARED_TEXT_STYLES>;

// `style` shared with the texts recently composed with an equal one, so a
// screen of texts in a few styles keeps a few copies, not one a text, and
// a node updated to an element of the same style compares pointers. A
// style none of the kept `SHARED_TEXT_STYLES` equals gets a copy of its
// own, kept first; the last kept one goes. Read by reference: a style is
// some 300 bytes, which a move would copy at each text composed.
pub(crate) fn shared_text_style(style: &TextStyle) -> Arc<TextStyle> {
    crate::thread_state::with(|state| {
        let mut recent = state.recent_text_styles.borrow_mut();
        if let Some(kept) = recent.find(|kept| kept.matches(style)) {
            return Arc::clone(&kept.style);
        }
        let kept = recent.keep(SharedTextStyle {
            font_size: style.span_style.font_size,
            color: style.span_style.color,
            font_weight: style.span_style.font_weight,
            style: Arc::new(style.clone()),
            render_hash: style.render_hash(),
        });
        Arc::clone(&kept.style)
    })
}

// The render hash of `style`: the one kept with it while it is a shared
// style, which every text of a screen in a few styles is, or its own.
#[inline]
pub(crate) fn style_render_hash(style: &Arc<TextStyle>) -> u64 {
    let kept = crate::thread_state::with(|state| {
        state
            .recent_text_styles
            .borrow()
            .peek(|kept| Arc::ptr_eq(&kept.style, style))
            .map(|kept| kept.render_hash)
    });
    kept.unwrap_or_else(|| style.render_hash())
}

impl Hash for TextModifierElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.text.render_hash().hash(state);
        self.options.hash(state);
        self.density.density().to_bits().hash(state);
    }
}

impl ModifierNodeElement for TextModifierElement {
    type Node = TextModifierNode;
    const FROM_NODE: Option<fn(&TextModifierNode) -> Self> = Some(|node| Self {
        text: node.annotated_text(),
        style: Arc::clone(&node.style),
        options: node.options(),
        density: node.density(),
    });

    const NEEDS_SELF_HANDLE: bool = true;

    fn create(&self) -> Self::Node {
        TextModifierNode::new(
            self.text.clone(),
            Arc::clone(&self.style),
            self.options,
            self.density,
        )
    }

    fn create_with_handle(&self, handle: &WeakNodeHandle<Self::Node>) -> Self::Node {
        TextModifierNode::with_self_handle(
            self.text.clone(),
            Arc::clone(&self.style),
            self.options,
            self.density,
            handle.clone(),
        )
    }

    fn update(&self, node: &mut Self::Node) {
        node.show(self.text.clone(), &self.style, self.options, self.density);
    }

    fn equals_node(&self, node: &TextModifierNode) -> bool {
        node.equals_annotated(&self.text)
            && (Arc::ptr_eq(&self.style, &node.style) || *self.style == *node.style)
            && self.options == node.options()
            && self.density == node.density()
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT | NodeCapabilities::DRAW | NodeCapabilities::SEMANTICS
    }
}
