use std::rc::Rc;

use cranpose_ui_layout::ParentData;

// A chain's parent data, which the records of its node's parent share:
// `None` for the default data, which most nodes carry. A chain keeps the
// pointer while its data stays equal, so one pointer test tells a record
// that nothing changed.
#[derive(Clone, Debug, Default)]
pub(crate) struct SharedParentData(Option<Rc<ParentData>>);

impl SharedParentData {
    pub(in crate::modifier) const NONE: Self = Self(None);

    // The chain clears default data separately. Children made one after the
    // other often request the same fill, so `last` holds the data that a chain
    // was given last. Custom layout data belongs to its own child.
    pub(in crate::modifier) fn set(&mut self, data: ParentData, last: &mut Self) {
        let shares = data.layout_data.is_none();
        if shares
            && let Some(other) = &last.0
            && other.weight.to_bits() == data.weight.to_bits()
            && other.fill_width_fraction.to_bits() == data.fill_width_fraction.to_bits()
            && other.fill_height_fraction.to_bits() == data.fill_height_fraction.to_bits()
            && **other == data
        {
            self.0 = Some(Rc::clone(other));
            return;
        }
        if self.same(last) {
            // Else the chain could not write into its own block.
            *last = Self::NONE;
        }
        if let Some(held) = self.0.as_mut().and_then(Rc::get_mut) {
            *held = data;
        } else {
            self.0 = Some(Rc::new(data));
        }
        if shares {
            *last = self.clone();
        }
    }

    pub(crate) fn read<R>(&self, read: impl FnOnce(&ParentData) -> R) -> R {
        match &self.0 {
            Some(data) => read(data),
            None => read(&ParentData::default()),
        }
    }

    #[inline]
    pub(crate) fn is_some(&self) -> bool {
        self.0.is_some()
    }

    #[inline]
    pub(crate) fn as_ref(&self) -> Option<&ParentData> {
        self.0.as_deref()
    }

    // Whether both share one data, so that it cannot differ.
    pub(crate) fn same(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(data), Some(other)) => Rc::ptr_eq(data, other),
            _ => false,
        }
    }
}
