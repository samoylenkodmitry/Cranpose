//! Text widget implementation
//!
//! This implementation follows Jetpack Compose's BasicText architecture where text content
//! is implemented as a modifier node rather than as a measure policy. This properly separates
//! concerns: MeasurePolicy handles child layout, while TextModifierNode handles text content
//! measurement, drawing, and semantics.

use std::{rc::Rc, sync::Arc};

use cranpose_core::{MutableState, NodeId, State};

use crate::{
    modifier::Modifier,
    text::{SharedTextStyle, TextLayoutOptions, TextOptions, TextOverflow, TextStyle},
    text_modifier_node::{TextModifierElement, shared_text_style},
    widgets::{
        layout::{ModifierApply, NodeModifier},
        nodes::LayoutNode,
    },
};

/// Text produced by a callback that runs each time the text composes, so state read in the callback
/// recomposes the text.
#[derive(Clone)]
pub struct DynamicTextSource(Rc<dyn Fn() -> crate::text::AnnotatedString>);

impl DynamicTextSource {
    /// Creates a source whose text `resolver` returns.
    pub fn new<F>(resolver: F) -> Self
    where
        F: Fn() -> crate::text::AnnotatedString + 'static,
    {
        Self(Rc::new(resolver))
    }

    fn resolve(&self) -> crate::text::AnnotatedString {
        (self.0)()
    }
}

impl PartialEq for DynamicTextSource {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// Where a text widget gets its text.
#[derive(Clone, PartialEq)]
pub enum TextSource {
    /// A fixed text.
    Static(crate::text::AnnotatedString),
    /// A text produced by a callback each time the widget composes.
    Dynamic(DynamicTextSource),
}

impl TextSource {
    fn resolve(self) -> crate::text::AnnotatedString {
        match self {
            Self::Static(text) => text,
            Self::Dynamic(dynamic) => dynamic.resolve(),
        }
    }
}

// The most bytes past its text that an owned string keeps in its room once a
// text shows it: what `format!` and `to_string` leave past a short number.
pub(crate) const SPARE_ROOM_KEPT: usize = 8;

/// A fixed text as a widget was given it, which the widget compares with the
/// text its node shows without making a copy, and gives the node when the
/// node shows another.
#[doc(hidden)]
pub enum StaticText {
    /// Characters with no styles, annotations or links, whose room the
    /// node takes.
    Owned(String),
    /// Characters with no styles, annotations or links, which the node
    /// copies.
    Borrowed(&'static str),
    /// An annotated string.
    Annotated(crate::text::AnnotatedString),
}

impl Default for StaticText {
    fn default() -> Self {
        Self::Borrowed("")
    }
}

// Out of line, as the comparison below: a text group compares and keeps its
// text, and inlined there each would be one more copy in every build.
impl Clone for StaticText {
    #[inline(never)]
    fn clone(&self) -> Self {
        match self {
            Self::Owned(text) => Self::Owned(text.clone()),
            Self::Borrowed(text) => Self::Borrowed(text),
            Self::Annotated(text) => Self::Annotated(text.clone()),
        }
    }
}

impl PartialEq for StaticText {
    #[inline(never)]
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Owned(text), Self::Owned(other)) => text == other,
            (Self::Borrowed(text), Self::Borrowed(other)) => text == other,
            (Self::Annotated(text), Self::Annotated(other)) => text == other,
            _ => false,
        }
    }
}

impl StaticText {
    pub(crate) fn is_shown(
        &self,
        content: &Arc<crate::text::RenderString>,
        annotated_with_handlers: Option<&crate::text::AnnotatedString>,
    ) -> bool {
        match self {
            Self::Owned(text) => annotated_with_handlers.is_none() && content.is_plain(text),
            Self::Borrowed(text) => annotated_with_handlers.is_none() && content.is_plain(text),
            Self::Annotated(text) => match annotated_with_handlers {
                Some(shown) => shown == text,
                None => {
                    !text.has_clickable_links()
                        && (Arc::ptr_eq(content, text.render_string())
                            || **content == **text.render_string())
                }
            },
        }
    }

    // The text as an annotated string, in the room of a string a text gave
    // up when the app context keeps one. An owned string keeps its room for
    // as long as the text shows it, so a room with more than
    // `SPARE_ROOM_KEPT` bytes past the text gives the rest back first.
    #[inline]
    pub(crate) fn into_annotated_in_initial(
        self,
        context: Option<&crate::render_state::AppContext>,
    ) -> crate::text::AnnotatedString {
        match self {
            Self::Borrowed(text) => match context {
                Some(context) => context.text.plain_text_initial(text),
                None => text.into(),
            },
            Self::Owned(text) => match context {
                Some(context) => context.text.plain_string_initial(text),
                None => into_owned_without_context(text),
            },
            Self::Annotated(text) => text,
        }
    }

    pub(crate) fn into_annotated_in_updated(
        self,
        context: Option<&crate::render_state::AppContext>,
    ) -> crate::text::AnnotatedString {
        match self {
            Self::Owned(mut text) => {
                if text.capacity() - text.len() > SPARE_ROOM_KEPT {
                    text.shrink_to_fit();
                }
                match context {
                    Some(context) => context.text.plain_string(text),
                    None => crate::text::AnnotatedString::new(text),
                }
            }
            Self::Borrowed(text) => match context {
                Some(context) => context.text.plain_text(text),
                None => text.into(),
            },
            Self::Annotated(text) => text,
        }
    }

    pub(crate) fn into_plain_render(
        self,
        context: Option<&crate::render_state::AppContext>,
    ) -> Arc<crate::text::RenderString> {
        self.into_annotated_in_updated(context).into_render_string()
    }

    fn into_annotated(self) -> crate::text::AnnotatedString {
        crate::thread_state::with(|state| {
            let stack = state.app_context_stack.borrow();
            self.into_annotated_in_updated(stack.last().map(Rc::as_ref))
        })
    }

    pub(crate) fn into_annotated_initial(self) -> crate::text::AnnotatedString {
        crate::thread_state::with(|state| {
            let stack = state.app_context_stack.borrow();
            self.into_annotated_in_initial(stack.last().map(Rc::as_ref))
        })
    }
}

#[cold]
#[inline(never)]
fn into_owned_without_context(mut text: String) -> crate::text::AnnotatedString {
    if text.capacity() - text.len() > SPARE_ROOM_KEPT {
        text.shrink_to_fit();
    }
    crate::text::AnnotatedString::new(text)
}

#[doc(hidden)]
pub trait IntoTextSource {
    fn into_text_source(self) -> TextSource;

    /// The text, when it is fixed; the source itself, which a text reads
    /// from a state or a callback each time it composes, when not.
    fn into_static_text(self) -> Result<StaticText, Self>
    where
        Self: Sized,
    {
        Err(self)
    }

    /// The text as its widget composes it, in the widget's own group: a
    /// state or a callback read now, so the read recomposes the widget alone.
    fn into_composed_text(self) -> crate::text::AnnotatedString
    where
        Self: Sized,
    {
        self.into_text_source().resolve()
    }
}

impl IntoTextSource for StaticText {
    fn into_text_source(self) -> TextSource {
        TextSource::Static(self.into_annotated())
    }

    fn into_static_text(self) -> Result<StaticText, Self> {
        Ok(self)
    }
}

impl IntoTextSource for String {
    fn into_text_source(self) -> TextSource {
        TextSource::Static(crate::text::AnnotatedString::from(self))
    }

    fn into_static_text(self) -> Result<StaticText, Self> {
        Ok(StaticText::Owned(self))
    }
}

impl IntoTextSource for &'static str {
    fn into_text_source(self) -> TextSource {
        TextSource::Static(crate::text::AnnotatedString::from(self))
    }

    fn into_static_text(self) -> Result<StaticText, Self> {
        Ok(StaticText::Borrowed(self))
    }
}

impl IntoTextSource for crate::text::AnnotatedString {
    fn into_text_source(self) -> TextSource {
        TextSource::Static(self)
    }

    fn into_static_text(self) -> Result<StaticText, Self> {
        Ok(StaticText::Annotated(self))
    }
}

// A source that reads `text` each time it resolves.
fn reading(text: impl Fn() -> String + 'static) -> TextSource {
    TextSource::Dynamic(DynamicTextSource::new(move || {
        crate::text::AnnotatedString::from(text())
    }))
}

// A state's and a callback's source reads them each time it resolves, so a
// source made once follows them. Its widget reads them as it composes, in
// its own group, with no source made. A value formats outside the state's
// borrow: its `ToString` may write the state.
macro_rules! state_text_source {
    ($state:ident) => {
        impl<T> IntoTextSource for $state<T>
        where
            T: ToString + Clone + 'static,
        {
            fn into_text_source(self) -> TextSource {
                reading(move || self.with(T::to_string))
            }

            fn into_composed_text(self) -> crate::text::AnnotatedString {
                StaticText::Owned(self.with(T::to_string)).into_annotated()
            }
        }
    };
}

state_text_source!(State);
state_text_source!(MutableState);

impl<F> IntoTextSource for F
where
    F: Fn() -> String + 'static,
{
    fn into_text_source(self) -> TextSource {
        reading(self)
    }

    fn into_composed_text(self) -> crate::text::AnnotatedString {
        StaticText::Owned(self()).into_annotated()
    }
}

impl IntoTextSource for DynamicTextSource {
    fn into_text_source(self) -> TextSource {
        TextSource::Dynamic(self)
    }
}

// The style in the locale in force, where the app localizes.
fn localize_text_style(style: SharedTextStyle) -> SharedTextStyle {
    #[cfg(feature = "localization")]
    let style = crate::localization::apply_shared_text_locale(style);
    style
}

// Composes a text widget with already-normalized `options`: a fixed text
// outside a selection container composes in its caller's group; any other in a
// group of its own.
#[track_caller]
fn compose_text<S>(
    text: S,
    modifier: Modifier,
    style: SharedTextStyle,
    options: TextLayoutOptions,
) -> NodeId
where
    S: IntoTextSource + Clone + PartialEq + 'static,
{
    match text.into_static_text() {
        Ok(fixed)
            if crate::widgets::selection_container::current_selection_registrar().is_none() =>
        {
            static_text::Text(fixed, modifier, style, options)
        }
        Ok(fixed) => text_group::Text(fixed, modifier, style, options),
        Err(text) => text_group::Text(text, modifier, style, options),
    }
}

// The modifier of a text's node as a text widget sets it: the caller's
// modifier, then the text's element, made only when the node does not show
// them already. A node that shows another text takes the text in place.
struct TextNodeModifier {
    modifier: Modifier,
    // The text as the widget has it, until a node takes it.
    text: StaticText,
    style: Option<SharedTextStyle>,
    options: TextLayoutOptions,
    density_id: u16,
}

impl TextNodeModifier {
    #[inline(never)]
    fn take_element(&mut self) -> TextModifierElement {
        TextModifierElement::with_shared_style(
            std::mem::take(&mut self.text).into_annotated_initial(),
            self.style.take().unwrap_or_default(),
            self.options,
            crate::density::density_by_id(self.density_id),
        )
    }

    #[cold]
    #[inline(never)]
    fn fill_modifier_slow(&mut self, node: &mut LayoutNode) {
        let mut element = Some(self.take_element());
        node.apply_modifier(&self.modifier, Some(&mut element), ModifierApply::Fill);
    }

    // Shows the text in the text node after the caller's modifier in
    // `node`'s chain, comparing it once: whether the node took another text,
    // or `None` when the chain holds no such node. An inspection build keeps
    // the inspector metadata of the whole modifier, so another text goes
    // through the modifier. The node takes the text: the modifier compares
    // it no more.
    fn show_in(&mut self, node: &LayoutNode) -> Option<bool> {
        let style = self.style.as_ref()?;
        let text = &mut self.text;
        let options = self.options;
        let density = crate::density::density_by_id(self.density_id);
        node.with_text_node_after(&self.modifier, |text_node| {
            let same_look = text_node.looks(style, options, density);
            if same_look && text_node.reads(text) {
                return Some(false);
            }
            if cfg!(feature = "inspection") {
                return None;
            }
            if same_look {
                text_node.show_static_text(std::mem::take(text), style);
            } else {
                let shown = std::mem::take(text).into_annotated();
                text_node.show(shown, style, options, density);
            }
            Some(true)
        })?
    }
}

impl NodeModifier for TextNodeModifier {
    #[inline]
    fn has_provided_locals(&self) -> bool {
        self.modifier.has_provided_locals()
    }

    #[inline]
    fn is_trivial_to_drop(&self) -> bool {
        const {
            assert!(
                !std::mem::needs_drop::<TextLayoutOptions>(),
                "TextLayoutOptions has no drop glue"
            );
        }
        let Self {
            modifier,
            text,
            style,
            options: _,
            density_id: _,
        } = self;
        modifier.is_trivial_to_drop() && matches!(text, StaticText::Borrowed(_)) && style.is_none()
    }

    fn provided_locals(&self) -> Vec<cranpose_core::ProvidedValue> {
        self.modifier.provided_composition_locals()
    }

    fn fill_modifier(&mut self, node: &mut LayoutNode) {
        if self.modifier.is_empty()
            && node.can_fill_fresh_text_node()
            && let Some(style) = self.style.take()
        {
            let text = std::mem::take(&mut self.text);
            let options = self.options;
            node.fill_fresh_text_node(text, style, options);
            return;
        }
        self.fill_modifier_slow(node);
    }

    fn set_on(&mut self, node: &mut LayoutNode) {
        // A node that shows another text takes this one in its text node,
        // with no modifier made for it, as a ticker's does each frame.
        match self.show_in(node) {
            Some(true) => node.note_last_node_updated(),
            Some(false) => {}
            None => {
                let mut element = Some(self.take_element());
                node.apply_modifier(&self.modifier, Some(&mut element), ModifierApply::Set);
            }
        }
    }
}

// The text widget of a fixed text, named `Text` for the source traces
// inspection shows.
mod static_text {
    use cranpose_core::NodeId;

    use super::{StaticText, TextNodeModifier, localize_text_style};
    use crate::{
        modifier::Modifier,
        text::{SharedTextStyle, TextLayoutOptions},
        widgets::layout::{LayoutEnvironment, compose_empty_layout},
    };

    // Composes in its caller's group without an extra composer scope: a fixed
    // text reads no state, and its node holds what a later composition compares,
    // recording the `Text` source trace only when inspection is enabled.
    #[track_caller]
    #[expect(non_snake_case, reason = "names follow Compose's casing")]
    pub(super) fn Text(
        text: StaticText,
        modifier: Modifier,
        style: SharedTextStyle,
        options: TextLayoutOptions,
    ) -> NodeId {
        #[cfg(feature = "inspection")]
        let _cranpose_source_scope = cranpose_core::__inline_source_scope(
            "Text",
            file!(),
            line!(),
            env!("CARGO_MANIFEST_DIR"),
        );
        let style = localize_text_style(style);
        let environment = LayoutEnvironment::current();
        compose_empty_layout(
            TextNodeModifier {
                modifier,
                text,
                style: Some(style),
                options,
                density_id: environment.density_id,
            },
            environment,
        )
    }
}

// The text widget in a group of its own, named `Text` for the source traces
// inspection shows: a text read from a state or a callback, whose scope that
// read recomposes alone, or one in a selection container, which remembers
// its place in the container's selection.
mod text_group {
    use cranpose_core::NodeId;

    use super::{IntoTextSource, StaticText, TextNodeModifier, localize_text_style};
    use crate::{
        composable,
        modifier::Modifier,
        text::{SharedTextStyle, TextLayoutOptions},
        widgets::layout::{LayoutEnvironment, compose_empty_layout},
    };

    // Its stored parameters hold the style `shared_text_style` shares with
    // equal ones, eight bytes where a style takes 320, and compare it by
    // pointer.
    #[composable]
    pub(super) fn Text<S>(
        text: S,
        modifier: Modifier,
        style: SharedTextStyle,
        options: TextLayoutOptions,
    ) -> NodeId
    where
        S: IntoTextSource + Clone + PartialEq + 'static,
    {
        text_node(text.into_composed_text(), modifier, style, options)
    }

    // What the group makes of any text type. Out of line, one copy: the group
    // of each text type would repeat it.
    #[inline(never)]
    fn text_node(
        text: crate::text::AnnotatedString,
        modifier: Modifier,
        style: SharedTextStyle,
        options: TextLayoutOptions,
    ) -> NodeId {
        let style = localize_text_style(style);
        let environment = LayoutEnvironment::current();
        let modifier = match crate::widgets::selection_container::current_selection_registrar() {
            Some(registrar) => {
                registrar.attach_text(modifier, text.clone(), style.clone(), options)
            }
            None => modifier,
        };
        compose_empty_layout(
            TextNodeModifier {
                modifier,
                text: StaticText::Annotated(text),
                style: Some(style),
                options,
                density_id: environment.density_id,
            },
            environment,
        )
    }
}

/// Displays `text` in `style` with the given layout `options`. Compose's `BasicText`.
#[track_caller]
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Compose's Text takes its style by value; the function shares it without a copy"
)]
pub fn BasicTextWithOptions<S>(
    text: S,
    modifier: Modifier,
    style: TextStyle,
    options: TextLayoutOptions,
) -> NodeId
where
    S: IntoTextSource + Clone + PartialEq + 'static,
{
    compose_text(
        text,
        modifier,
        shared_text_style(&style),
        options.normalized(),
    )
}

/// Displays `text` in `style` with the given overflow, wrapping and line limits. Compose's
/// `BasicText`.
#[track_caller]
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Compose's Text takes its style by value; the function shares it without a copy"
)]
pub fn BasicText<S>(
    text: S,
    modifier: Modifier,
    style: TextStyle,
    overflow: TextOverflow,
    soft_wrap: bool,
    max_lines: usize,
    min_lines: usize,
) -> NodeId
where
    S: IntoTextSource + Clone + PartialEq + 'static,
{
    compose_text(
        text,
        modifier,
        shared_text_style(&style),
        TextLayoutOptions {
            overflow,
            soft_wrap,
            max_lines,
            min_lines,
        }
        .normalized(),
    )
}

/// Displays `value` in `style` with the given text `options`. Compose's `Text`.
#[track_caller]
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Compose's Text takes its style by value; the function shares it without a copy"
)]
pub fn TextWithOptions<S>(
    value: S,
    modifier: Modifier,
    style: TextStyle,
    options: TextOptions,
) -> NodeId
where
    S: IntoTextSource + Clone + PartialEq + 'static,
{
    compose_text(
        value,
        modifier,
        shared_text_style(&style),
        TextLayoutOptions::from(options),
    )
}

/// Displays plain or annotated text with the supplied style. The modifier
/// controls layout, appearance and input around the text.
///
/// # Example
///
/// ```rust
/// use cranpose_ui::*;
///
/// #[composable]
/// fn Greeting() {
///     Text(
///         "Hello",
///         Modifier::empty().padding(16.0),
///         TextStyle::default(),
///     );
/// }
/// ```
#[track_caller]
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Compose's Text takes its style by value; the function shares it without a copy"
)]
pub fn Text<S>(value: S, modifier: Modifier, style: TextStyle) -> NodeId
where
    S: IntoTextSource + Clone + PartialEq + 'static,
{
    compose_text(
        value,
        modifier,
        shared_text_style(&style),
        TextLayoutOptions::default(),
    )
}

#[cfg(test)]
#[path = "tests/text_tests.rs"]
mod tests;
