#[cfg(feature = "whole-advances")]
use harfrust::font::Font;
use harfrust::{Direction, Feature, Script as ShapingScript, Tag};

use super::{PlanAsk, Shaper, ShapingFace};
use crate::{
    font::{FontStyle, FontWeight},
    plain_glyphs::ShortShapedAscii,
    script::Script,
    typeface::Typeface,
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "short plain ASCII shaper helpers live in their own submodule"
)]
impl Shaper {
    #[inline]
    pub(crate) fn plan_epoch(&self) -> usize {
        self.plan_epoch
    }

    #[cfg(feature = "whole-advances")]
    #[inline]
    pub(crate) fn font_at(&self, face_index: usize) -> &Font {
        &self.faces[face_index].font
    }

    // Resolves or creates the LTR default-feature plain plan for `(typeface,
    // weight, style, script)` and returns `(plan_epoch, face_index, plain_index)`.
    pub(crate) fn plain_ltr_plan(
        &mut self,
        typeface: &Typeface,
        weight: FontWeight,
        style: FontStyle,
        script: Script,
    ) -> Option<(usize, usize, usize)> {
        let face = self.face(typeface, weight, style);
        let asked = PlanAsk {
            rtl: false,
            script: script.tag(),
        };
        let plan = match self.faces[face].last.filter(|last| last.0 == asked) {
            Some((_, plan)) => plan,
            None => {
                let shaping_script = ShapingScript::from_iso15924_tag(Tag::new(&script.tag()));
                self.features.clear();
                self.features.push(Feature::new(Tag::new(b"trak"), 0, ..));
                let plan = self.plan(face, Direction::LeftToRight, shaping_script, None);
                self.faces[face].last = Some((asked, plan));
                self.uses[face].used = self.made;
                plan
            }
        };
        let plain = self.faces[face].plans[plan].plain?;
        Some((self.plan_epoch, face, plain))
    }

    #[inline]
    pub(crate) fn shape_short_ascii(
        &mut self,
        (face_index, plain_index): (usize, usize),
        typeface: &Typeface,
        bytes: &[u8],
    ) -> Option<ShortShapedAscii> {
        self.uses[face_index].used = self.made;
        let ShapingFace { font, plain, .. } = &mut self.faces[face_index];
        plain[plain_index].shape_short_ascii((font, typeface), bytes)
    }
}
