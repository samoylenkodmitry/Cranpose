use std::rc::Rc;

use cranpose_ui_layout::ParentData;

// A chain's parent data, which the records of its node's parent share:
// `None` for the default data, which most nodes carry. A chain keeps the
// pointer while its data stays equal, so one pointer test tells a record
// that nothing changed.
#[derive(Clone, Debug, Default)]
pub(crate) struct SharedParentData(Option<Rc<ParentData>>);

impl SharedParentData {
    // The chain clears default data separately. Consecutive children often
    // request the same fill. Custom layout data belongs to its own child.
    pub(in crate::modifier) fn set(&mut self, data: ParentData, previous: Option<&Self>) {
        if let Some(held) = self.0.as_mut().and_then(Rc::get_mut) {
            *held = data;
        } else if data.layout_data.is_none()
            && let Some(other) = previous.and_then(|previous| previous.0.as_ref())
            && other.weight.to_bits() == data.weight.to_bits()
            && other.fill_width_fraction.to_bits() == data.fill_width_fraction.to_bits()
            && other.fill_height_fraction.to_bits() == data.fill_height_fraction.to_bits()
            && **other == data
        {
            self.0 = Some(Rc::clone(other));
        } else {
            self.0 = Some(Rc::new(data));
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
