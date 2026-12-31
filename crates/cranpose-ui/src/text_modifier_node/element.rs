use std::hash::{Hash, Hasher};

use cranpose_foundation::{ModifierNodeElement, NodeCapabilities, WeakNodeHandle};
#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
use cranpose_text::PlainTextStyleKey;

use super::TextModifierNode;
use crate::{
    density::Density,
    text::{
        AnnotatedString, SharedTextStyle, SpanStyle, TextLayoutOptions, TextStyle, TextUnit,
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
    style: SharedTextStyle,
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
        style: SharedTextStyle,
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
        style: &SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
    ) -> bool {
        self.text == *text
            && self.style == *style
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

// A text style recently composed, which [`shared_text_style`] shares, and the
// settings that styles differ in most, folded in one word: styles compare in
// full only where it is equal.
pub(crate) struct RecentTextStyle {
    settings: u32,
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    plain: Option<PlainTextStyleKey>,
    style: SharedTextStyle,
}

#[inline(never)]
fn styles_equal(a: &TextStyle, b: &TextStyle) -> bool {
    a == b
}

impl RecentTextStyle {
    #[inline]
    fn matches(&self, settings: u32, style: &TextStyle) -> bool {
        if self.settings != settings {
            return false;
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
        if let Some(plain) = self.plain {
            return plain.matches_style(style);
        }
        styles_equal(&self.style, style)
    }
}

// The size, color and weight of `style` folded in one word.
#[inline]
fn common_settings(style: &SpanStyle) -> u32 {
    let size = match style.font_size {
        TextUnit::Unspecified => 0,
        TextUnit::Sp(size) => size.to_bits(),
        TextUnit::Em(size) => !size.to_bits(),
    };
    let color = style.color.map_or(0, |color| {
        color.0.to_bits()
            ^ color.1.to_bits().rotate_left(8)
            ^ color.2.to_bits().rotate_left(16)
            ^ color.3.to_bits().rotate_left(24)
    });
    let weight = style.font_weight.map_or(0, |weight| u32::from(weight.0));
    size ^ color.rotate_left(4) ^ weight
}

// The text styles recently composed, which [`shared_text_style`] shares, with
// a direct-mapped slot hint so alternating styles hit on the first probe
// without swapping `RecentValues::order`.
pub(crate) struct RecentTextStyles {
    recent: RecentValues<RecentTextStyle, SHARED_TEXT_STYLES>,
    hint: [u8; 8],
}

impl RecentTextStyles {
    pub(crate) const fn new() -> Self {
        Self {
            recent: RecentValues::new(),
            hint: [u8::MAX; 8],
        }
    }

    #[inline]
    fn bucket(settings: u32) -> usize {
        ((settings ^ (settings >> 16)) & 7) as usize
    }

    #[inline]
    fn find_hint(&self, settings: u32, style: &TextStyle) -> Option<SharedTextStyle> {
        let slot = self.hint[Self::bucket(settings)];
        let kept = self.recent.get(slot)?;
        kept.matches(settings, style).then(|| kept.style.clone())
    }

    fn lookup_or_insert(&mut self, settings: u32, style: &TextStyle) -> SharedTextStyle {
        let bucket = Self::bucket(settings);
        let slot = self.hint[bucket];
        if let Some(kept) = self.recent.get(slot)
            && kept.matches(settings, style)
        {
            return kept.style.clone();
        }
        if let Some(slot) = self.recent.find_slot(|kept| kept.matches(settings, style)) {
            self.hint[bucket] = slot;
            if let Some(kept) = self.recent.get(slot) {
                return kept.style.clone();
            }
        }
        self.insert_slow(bucket, settings, style)
    }

    #[cold]
    #[inline(never)]
    fn insert_slow(&mut self, bucket: usize, settings: u32, style: &TextStyle) -> SharedTextStyle {
        let shared = SharedTextStyle::new(style.clone());
        let slot = self.recent.keep_slot(RecentTextStyle {
            settings,
            #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
            plain: style.plain_key(),
            style: shared.clone(),
        });
        self.hint[bucket] = slot;
        shared
    }
}

// `style` shared with the texts recently composed with an equal one, so a
// screen of texts in a few styles keeps a few copies, not one a text, and
// a node updated to an element of the same style compares pointers. A
// style none of the kept `SHARED_TEXT_STYLES` equals gets a copy of its
// own, kept first; the last kept one goes. Read by reference: a style is
// some 300 bytes, which a move would copy at each text composed.
pub(crate) fn shared_text_style(style: &TextStyle) -> SharedTextStyle {
    let settings = common_settings(&style.span_style);
    if let Some(Some(kept)) = crate::thread_state::try_with(|state| {
        state.recent_text_styles.borrow().find_hint(settings, style)
    }) {
        return kept;
    }
    shared_text_style_slow(settings, style)
}

#[cold]
#[inline(never)]
fn shared_text_style_slow(settings: u32, style: &TextStyle) -> SharedTextStyle {
    crate::thread_state::with(|state| {
        state
            .recent_text_styles
            .borrow_mut()
            .lookup_or_insert(settings, style)
    })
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
        style: node.style.clone(),
        options: node.options(),
        density: node.density(),
    });

    const NEEDS_SELF_HANDLE: bool = true;

    fn create(&self) -> Self::Node {
        TextModifierNode::new(
            self.text.clone(),
            self.style.clone(),
            self.options,
            self.density,
        )
    }

    fn create_with_handle(&self, handle: &WeakNodeHandle<Self::Node>) -> Self::Node {
        TextModifierNode::with_self_handle(
            self.text.clone(),
            self.style.clone(),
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
            && self.style == node.style
            && self.options == node.options()
            && self.density == node.density()
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT | NodeCapabilities::DRAW | NodeCapabilities::SEMANTICS
    }
}
