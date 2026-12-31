use std::sync::Arc;

use super::{
    FLAG_CHANGED, FLAG_OVERFLOW_MASK, RareTextOptions, TextModifierNode, encode_source_bits,
    pack_text_state,
};
#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
use super::{TextLayoutCache, packed_state::pack_text_state_with_density_id};
use crate::{
    density::Density,
    render_state::AppContext,
    text::{
        AnnotatedString, RenderString, SharedTextStyle, TextLayoutOptions,
        layout_cache::CacheAdmission,
    },
    widgets::StaticText,
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "text node update methods live in their own module"
)]
impl TextModifierNode {
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(super) fn init_in_empty_slot(
        &mut self,
        text: AnnotatedString,
        style: SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
        density_id: u16,
    ) {
        let packed = pack_text_state_with_density_id(text, options, density, density_id);
        let initial_flags = encode_source_bits(CacheAdmission::First, packed.overflow_kind);
        self.text = packed.content;
        self.style = style;
        if let Some(rare) = packed.rare {
            self.cache.set(TextLayoutCache::from_rare(Some(rare)));
        }
        self.density_and_flags
            .set(u16::from_le_bytes([initial_flags, packed.density_id]));
        self.max_lines = packed.max_lines;
        self.min_lines_and_wrap = packed.min_lines_and_wrap;
    }

    // Lays the text out from `text`, `style` and normalized `options` from
    // now on, dropping the layouts prepared from the old ones. The node
    // takes the element's style even when it equals the current one, so
    // the element, the node and the layouts prepared next share one
    // copy; the old one leaves with the layouts that hold it.
    pub(super) fn update_source(
        &mut self,
        text: AnnotatedString,
        style: &SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
    ) {
        let normalized = options.normalized();
        let shared_style = self.style.ptr_eq(style);
        let same_style = shared_style || *self.style == **style;
        if self.equals_annotated(&text) && same_style && self.options() == normalized {
            if self.density() != density {
                self.update_density(density);
            }
            return;
        }
        if !shared_style {
            self.style = style.clone();
        }
        let context = crate::render_state::current_app_context();
        self.replace_text_with_context(text, normalized, density, context.as_deref());
    }

    #[inline(never)]
    fn replace_text_with_context(
        &mut self,
        text: AnnotatedString,
        options: TextLayoutOptions,
        density: Density,
        context: Option<&AppContext>,
    ) {
        let packed = pack_text_state(text, options, density);
        let replaced = std::mem::replace(&mut self.text, packed.content);
        self.max_lines = packed.max_lines;
        self.min_lines_and_wrap = packed.min_lines_and_wrap;
        let next_flags =
            FLAG_CHANGED | encode_source_bits(CacheAdmission::Changed, packed.overflow_kind);
        self.density_and_flags
            .set(u16::from_le_bytes([next_flags, packed.density_id]));
        self.cache.get_mut().retire(replaced, context);
        self.cache.get_mut().replace_rare(packed.rare);
    }

    fn update_density(&mut self, density: Density) {
        let (density_id, is_rare) = super::encode_density_id(density);
        let max_lines = u32::try_from(self.max_lines_value()).unwrap_or(u32::MAX);
        let min_lines = u16::try_from(self.min_lines_value()).unwrap_or(u16::MAX);
        self.set_density_id(density_id);
        let cache = self.cache.get_mut();
        if let Some(rare) = cache.rare_mut() {
            rare.rare_density = density;
        } else if is_rare {
            cache.replace_rare(Some(Box::new(RareTextOptions {
                scale_down_min_sp: 1.0,
                max_lines,
                min_lines,
                rare_density: density,
                annotated_with_handlers: None,
            })));
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn retire_text_on_drop(&mut self) {
        let Some(context) = crate::render_state::current_app_context() else {
            return;
        };
        let replaced = std::mem::replace(
            &mut self.text,
            Arc::clone(AnnotatedString::default().render_string()),
        );
        context.text.try_retire_render(replaced);
    }

    // Shows `text` when `looks` already matched, refilling plain storage in
    // place when unique or keeping one `AppContext` borrow across retirement
    // and replacement without building intermediate `AnnotatedString`s.
    pub(crate) fn show_static_text(&mut self, text: StaticText, style: &SharedTextStyle) {
        if let StaticText::Annotated(annotated) = text {
            self.show_text(annotated, style);
            return;
        }
        if !self.style.ptr_eq(style) {
            self.style = style.clone();
        }
        if self.cache.get_mut().handled_text().is_some() || !self.text.is_plain_text() {
            self.show_static_rare(text);
            return;
        }
        // Owned strings already hold heap buffers and keep `retired_strings`
        // stocked with free `Arc`s; only borrowed strings refill in place.
        if let StaticText::Borrowed(borrowed) = text
            && !borrowed.is_empty()
            && let Some(render) = Arc::get_mut(&mut self.text)
        {
            if render
                .plain_capacity()
                .is_some_and(|cap| cap > 128 && borrowed.len() <= 24)
            {
                *render = RenderString::plain_str(borrowed);
            } else {
                render.refill_plain(borrowed);
            }
            let overflow = self.flags() & FLAG_OVERFLOW_MASK;
            self.set_flags(
                FLAG_CHANGED | overflow | encode_source_bits(CacheAdmission::Changed, 0),
            );
            self.cache.get_mut().retire_in_place();
            return;
        }
        let context = crate::render_state::current_app_context();
        let next = text.into_plain_render(context.as_deref());
        let replaced = std::mem::replace(&mut self.text, next);
        let overflow = self.flags() & FLAG_OVERFLOW_MASK;
        self.set_flags(FLAG_CHANGED | overflow | encode_source_bits(CacheAdmission::Changed, 0));
        self.cache.get_mut().retire(replaced, context.as_deref());
    }

    #[cold]
    #[inline(never)]
    fn show_static_rare(&mut self, text: StaticText) {
        let context = crate::render_state::current_app_context();
        let annotated = text.into_annotated_in_updated(context.as_deref());
        self.show_text_with_context(annotated, context.as_deref());
    }

    // Shows `text`, which differs from what the node shows, in `style`, equal
    // to its own, and as the node showed the other: what a ticker asks for
    // each frame.
    pub(crate) fn show_text(&mut self, text: AnnotatedString, style: &SharedTextStyle) {
        if !self.style.ptr_eq(style) {
            self.style = style.clone();
        }
        let context = crate::render_state::current_app_context();
        self.show_text_with_context(text, context.as_deref());
    }

    fn show_text_with_context(&mut self, text: AnnotatedString, context: Option<&AppContext>) {
        // The handlers of a text's links stand among the rare options.
        if text.has_clickable_links() || self.cache.get_mut().handled_text().is_some() {
            self.replace_text_with_context(text, self.options(), self.density(), context);
            return;
        }
        let replaced = std::mem::replace(&mut self.text, text.into_render_string());
        let overflow = self.flags() & FLAG_OVERFLOW_MASK;
        self.set_flags(FLAG_CHANGED | overflow | encode_source_bits(CacheAdmission::Changed, 0));
        self.cache.get_mut().retire(replaced, context);
    }

    // Shows `text` in `style` with `options` on `density`'s grid in place
    // of what the node showed, as an equal element's update does.
    #[inline(never)]
    pub(crate) fn show(
        &mut self,
        text: AnnotatedString,
        style: &SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
    ) {
        self.update_source(text, style, options, density);
    }
}
