use std::rc::Rc;

use super::{Modifier, Point, SemanticsConfiguration, inspector_metadata};
use crate::{
    Indication, MutableInteractionSource, indication::current_indication,
    modifier_nodes::ClickableElement,
};

impl Modifier {
    /// Make the component clickable.
    ///
    /// The component shows the [`Indication`](crate::Indication) of
    /// [`local_indication`](crate::local_indication) where the modifier is made:
    /// while a pointer rests on it and while one presses it. A press that travels
    /// past the drag threshold stops showing at once and does not click.
    ///
    /// Example: `Modifier::empty().clickable(|pt| println!("Clicked at {:?}", pt))`
    pub fn clickable(self, handler: impl Fn(Point) + 'static) -> Self {
        self.clickable_default_handler(Rc::new(handler))
    }

    #[inline(never)]
    fn clickable_default_handler(self, handler: Rc<dyn Fn(Point)>) -> Self {
        self.clickable_indication_handler(current_indication(), handler)
    }

    /// Make the component clickable with `indication` in place of the one of
    /// [`local_indication`](crate::local_indication). Compose's
    /// `Modifier.clickable(interactionSource, indication, onClick)`.
    /// [`Indication::NONE`] is Compose's `indication = null`, for a control
    /// that draws its own hover and press.
    pub fn clickable_with_indication(
        self,
        indication: Indication,
        handler: impl Fn(Point) + 'static,
    ) -> Self {
        self.clickable_indication_handler(indication, Rc::new(handler))
    }

    #[inline(never)]
    fn clickable_indication_handler(
        self,
        indication: Indication,
        handler: Rc<dyn Fn(Point)>,
    ) -> Self {
        let element = ClickableElement::with_handler(handler).indication(indication);
        self.clickable_with_element(element)
    }

    pub(crate) fn clickable_with_source(
        self,
        interaction_source: MutableInteractionSource,
        indication: Indication,
        handler: impl Fn(Point) + 'static,
    ) -> Self {
        self.clickable_source_handler(interaction_source, indication, Rc::new(handler))
    }

    #[inline(never)]
    fn clickable_source_handler(
        self,
        interaction_source: MutableInteractionSource,
        indication: Indication,
        handler: Rc<dyn Fn(Point)>,
    ) -> Self {
        let element = ClickableElement::with_handler(handler)
            .indication(indication)
            .interaction_source(interaction_source);
        self.clickable_with_element(element)
    }

    #[inline(never)]
    fn clickable_with_element(self, element: ClickableElement) -> Self {
        let modifier = Self::with_element(element).with_inspector_metadata(inspector_metadata(
            "clickable",
            |info| {
                info.add_property("onClick", "provided");
            },
        ));
        self.then(pressable(modifier))
    }

    /// Make the component react synchronously to primary-pointer press while
    /// retaining ordinary click confirmation on release. It shows its
    /// indication as [`clickable`](Self::clickable) does.
    pub fn clickable_on_press(
        self,
        on_press: impl Fn(Point) + 'static,
        on_click: impl Fn(Point) + 'static,
    ) -> Self {
        self.clickable_on_press_handlers(Rc::new(on_press), Rc::new(on_click))
    }

    #[inline(never)]
    fn clickable_on_press_handlers(
        self,
        on_press: Rc<dyn Fn(Point)>,
        on_click: Rc<dyn Fn(Point)>,
    ) -> Self {
        let element =
            ClickableElement::with_handlers(on_press, on_click).indication(current_indication());
        let modifier = Self::with_element(element).with_inspector_metadata(inspector_metadata(
            "clickableOnPress",
            |info| {
                info.add_property("onPress", "provided");
                info.add_property("onClick", "provided");
            },
        ));
        self.then(pressable(modifier))
    }
}

// What every control a pointer presses also gets: a reader's click, and a
// focus target with the keyboard ring, so Tab reaches it and Enter presses
// it.
fn pressable(modifier: Modifier) -> Modifier {
    modifier
        .then(
            Modifier::empty().stable_semantics(|config: &mut SemanticsConfiguration| {
                config.is_clickable = true;
            }),
        )
        .focusable()
}
