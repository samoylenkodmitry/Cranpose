use std::{ops::Deref, sync::Arc};

use crate::style::TextStyle;

/// A [`TextStyle`] shared by the texts that show it, with its
/// [`TextStyle::render_hash`], which it holds from the start: caches key
/// each text by the hash of its style, so a text drawn each frame reads it
/// and hashes nothing.
#[derive(Clone, Debug)]
pub struct SharedTextStyle(Arc<HashedTextStyle>);

#[derive(Debug)]
struct HashedTextStyle {
    style: TextStyle,
    render_hash: u64,
}

impl SharedTextStyle {
    /// Shares `style`.
    pub fn new(style: TextStyle) -> Self {
        let render_hash = style.render_hash();
        Self(Arc::new(HashedTextStyle { style, render_hash }))
    }

    /// The [`TextStyle::render_hash`] of the style.
    #[inline]
    pub fn render_hash(&self) -> u64 {
        self.0.render_hash
    }

    /// Whether `other` shares the same allocation, which a comparison of two
    /// texts asks first.
    #[inline]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Deref for SharedTextStyle {
    type Target = TextStyle;

    #[inline]
    fn deref(&self) -> &TextStyle {
        &self.0.style
    }
}

impl PartialEq for SharedTextStyle {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.ptr_eq(other) || **self == **other
    }
}

impl Default for SharedTextStyle {
    fn default() -> Self {
        Self::new(TextStyle::default())
    }
}

impl From<TextStyle> for SharedTextStyle {
    fn from(style: TextStyle) -> Self {
        Self::new(style)
    }
}
